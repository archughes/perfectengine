//! Non-tree assets: chiselled rocks, CSG ruins, lanterns and the tea pavilion.

use crate::geometry::implicit::{FieldError, FieldProgram, Vec3};
use super::asset::{Material, Shape, SourceSurfel};
use super::noise::{fbm3, smoothstep, Rng};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// A boulder: the intersection of random half-spaces, softened and weathered.
pub fn rock(seed: u64, surfels: usize) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed ^ 0x0C4);
    let planes: Vec<(Vec3, f32)> = (0..14)
        .map(|_| (rng.direction(), rng.range(0.55, 0.95)))
        .collect();
    let squash = Vec3::new(rng.range(0.8, 1.3), rng.range(0.55, 0.9), rng.range(0.8, 1.3));
    let offset = Vec3::new(rng.range(0.0, 90.0), 0.0, 0.0);
    let point = |direction: Vec3| {
        // Soft minimum over the plane distances rounds the chipped edges.
        let sharpness = 14.0;
        let sum: f32 = planes
            .iter()
            .map(|(normal, distance)| (-sharpness * distance / direction.dot(*normal).max(0.08)).exp())
            .sum();
        let radius = -sum.ln() / sharpness;
        let relief = 0.09 * fbm3(direction * 2.6 + offset, 5, 3) + 0.02 * fbm3(direction * 14.0 + offset, 3, 4);
        let p = direction * (radius.min(1.1) * (1.0 + relief));
        Vec3::new(p.x * squash.x, p.y * squash.y, p.z * squash.z)
    };
    let radius = (4.0 / surfels as f32).sqrt() * 1.35;
    let step = 0.6 / (surfels as f32).sqrt();
    (0..surfels)
        .map(|index| {
            // Fibonacci sphere: even coverage without clustering at the poles.
            let y = 1.0 - (index as f32 + 0.5) * 2.0 / surfels as f32;
            let ring = (1.0 - y * y).max(0.0).sqrt();
            let angle = index as f32 * 2.399_963;
            let direction = Vec3::new(ring * angle.cos(), y, ring * angle.sin());
            let side = direction.any_perpendicular();
            let other = direction.cross(side);
            let position = point(direction);
            let along = point((direction + side * step).normalized_or(direction)) - position;
            let across = point((direction + other * step).normalized_or(direction)) - position;
            let mut normal = along.cross(across).normalized_or(direction);
            if normal.dot(direction) < 0.0 {
                normal = -normal;
            }
            let mottle = 0.5 + 0.5 * fbm3(position * 6.0 + offset, 4, 8);
            let shade = 0.13 + 0.17 * mottle;
            let moss = smoothstep(0.35, 0.8, normal.y + 0.5 * fbm3(position * 3.0 + offset, 3, 9));
            let stone = [shade * 1.04, shade, shade * 0.93];
            let green = [0.05, 0.085, 0.022];
            let mut surfel = SourceSurfel::disc(position, normal, radius, [0.0; 3], Material::Rock);
            surfel.color = std::array::from_fn(|c| stone[c] + (green[c] - stone[c]) * moss * 0.85);
            surfel.ao = (0.45 + 0.55 * smoothstep(-0.6, 0.4, position.y)) * (0.8 + 0.2 * mottle);
            surfel
        })
        .collect()
}

/// Bedded coastal rock: a stack of slabs, each split along the same few joints
/// but worn back by its own amount, so that ledges and overhangs remain. The
/// same numbers give the surfels and the collider.
#[derive(Clone, Debug)]
pub struct Crag {
    slabs: Vec<Slab>,
    /// Direction the beds face; matches the ledges in the ground.
    up: Vec3,
    pub reach: f32,
    pub height: f32,
}

#[derive(Clone, Debug)]
struct Slab {
    low: f32,
    high: f32,
    faces: Vec<(Vec3, f32)>,
}

/// Crags continue this far below their origin.
const CRAG_ROOT: f32 = 0.9;

impl Crag {
    /// `reach` is the half width at the foot, `height` the top; both in metres.
    pub fn new(seed: u64, reach: f32, height: f32) -> Self {
        let mut rng = Rng::new(seed ^ 0xC4A6);
        let slender = (height / (2.0 * reach)).clamp(0.3, 1.6);
        let turn = rng.unit() * std::f32::consts::TAU;
        // Joint sets meet at sharp but uneven angles.
        let joints: Vec<(Vec3, f32, f32)> = (0..7)
            .map(|index| {
                let angle = turn + index as f32 / 7.0 * std::f32::consts::TAU + 0.3 * rng.signed();
                let lean = rng.range(-0.02, 0.24);
                (Vec3::new(angle.cos(), lean, angle.sin()).normalized_or(UP), reach * rng.range(0.62, 0.95), rng.unit())
            })
            .collect();
        let mut slabs = Vec::new();
        let mut low = -CRAG_ROOT;
        while low < height - 0.12 {
            let thick = if slabs.len() % 2 == 0 { rng.range(0.6, 0.95) } else { rng.range(0.28, 0.5) } * (0.5 + 0.35 * reach).min(1.0);
            let high = (low + thick).min(height);
            let level = (high / height).max(0.0);
            let worn = reach * (0.05 + 0.2 * rng.unit().powi(2));
            let mut faces: Vec<(Vec3, f32)> = joints
                .iter()
                .map(|&(normal, distance, own)| {
                    // Upper beds have lost more blocks than lower ones.
                    let lost = if rng.unit() < 0.22 + 0.3 * level { reach * 0.35 * rng.unit() } else { 0.0 };
                    let taper = reach * level * (0.12 + 0.5 * own) / slender.max(0.8);
                    (normal, (distance - worn - lost - taper).max(reach * 0.14))
                })
                .collect();
            if rng.unit() < 0.5 {
                // A corner broken away along a joint of its own.
                let angle = rng.unit() * std::f32::consts::TAU;
                faces.push((Vec3::new(angle.cos(), 0.35 * rng.signed(), angle.sin()).normalized_or(UP), reach * rng.range(0.25, 0.6)));
            }
            slabs.push(Slab { low, high, faces });
            low = high;
        }
        Self { slabs, up: Vec3::new(-0.11, 1.0, 0.17).normalized_or(UP), reach, height }
    }

    /// Distance to the surface, never overestimated.
    pub fn distance(&self, p: Vec3) -> f32 {
        let level = p.dot(self.up);
        self.slabs
            .iter()
            .map(|slab| {
                // Beds overlap a little, which leaves no surface between them.
                let flat = (level - slab.high).max(slab.low - 0.04 - level);
                slab.faces.iter().fold(flat, |far, &(normal, distance)| far.max(normal.dot(p) - distance))
            })
            .fold(f32::INFINITY, f32::min)
    }

    pub fn skin(&self, seed: u64, spacing: f32) -> Vec<SourceSurfel> {
        let half = (self.reach * 1.1).max((self.height + CRAG_ROOT) * 0.5 + 0.3);
        let middle = Vec3::new(0.0, (self.height - CRAG_ROOT) * 0.5, 0.0);
        let exact = |p: Vec3| Ok::<f32, std::convert::Infallible>(self.distance(p));
        let Ok(shell) = sample_shell(exact, half, middle, spacing);
        let offset = Vec3::new((seed % 97) as f32, 0.0, 0.0);
        shell
            .into_iter()
            // Near an edge the sampler stops a little short of the surface.
            .map(|(p, face)| {
                let closer = p - face * self.distance(p);
                (if self.distance(closer).abs() < self.distance(p).abs() { closer } else { p }, face)
            })
            .filter(|&(p, _)| self.distance(p).abs() < 0.25 * spacing)
            .map(|(p, face)| {
                let level = p.dot(self.up);
                let bed = self.slabs.iter().position(|slab| level < slab.high).unwrap_or(self.slabs.len() - 1);
                let grain = fbm3(p * 5.0 + offset, 4, 8);
                let layers = fbm3(Vec3::new(p.x * 0.6, level * 13.0, p.z * 0.6) + offset, 3, 9);
                let own = Rng::new(seed * 64 + bed as u64).unit();
                let shade = (0.17 + 0.13 * own) * (1.0 + 0.35 * grain + 0.3 * layers);
                // The foot of every riser sits in the shadow of the one above.
                let slab = &self.slabs[bed];
                let tucked = smoothstep(0.1, 0.0, level - slab.low) * (1.0 - face.y.abs());
                let tilt = Vec3::new(fbm3(p * 3.1, 2, 51), fbm3(p * 3.1, 2, 52), fbm3(p * 3.1, 2, 53)) * 0.3;
                let normal = (face + tilt).normalized_or(face);
                let lichen = 0.6 * smoothstep(0.25, 0.5, fbm3(p * 2.3 + offset, 4, 12)) * smoothstep(0.1, 0.6, face.y);
                let stone = [shade * 1.05, shade * 0.98, shade * 0.86];
                let gold = [0.3, 0.21, 0.06];
                let color = std::array::from_fn(|c| stone[c] + (gold[c] - stone[c]) * lichen);
                let mut surfel = SourceSurfel::disc(p + face * (0.012 * layers), normal, spacing * 0.8, color, Material::Rock);
                surfel.ao = 1.0 - 0.45 * tucked;
                surfel
            })
            .collect()
    }
}

/// Two metres of what the last high tide left behind: weed, pebbles and shells.
pub fn wrack(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed ^ 0x3EA);
    let mut surfels = Vec::new();
    let spot = |rng: &mut Rng, spread: f32| {
        let x = rng.signed() * 1.15;
        Vec3::new(x, 0.0, 0.1 * (x * 2.7 + seed as f32).sin() + spread * (rng.unit() + rng.unit() + rng.unit() - 1.5))
    };
    // Bladed weed, lying in heaps.
    for _ in 0..46 {
        let heap = spot(&mut rng, 0.09);
        let mut angle = rng.unit() * std::f32::consts::TAU;
        let mut p = heap + UP * 0.006;
        let shade = rng.range(0.6, 1.5);
        let green = rng.unit() < 0.25;
        let color = if green { [0.05 * shade, 0.08 * shade, 0.018 * shade] } else { [0.062 * shade, 0.04 * shade, 0.016 * shade] };
        let width = rng.range(0.008, 0.02);
        for step in 0..rng.index(9) + 6 {
            let along = Vec3::new(angle.cos(), 0.3 * (step as f32 * 1.3).sin(), angle.sin()).normalized_or(UP);
            let side = along.cross(UP).normalized_or(along.any_perpendicular());
            let normal = (side.cross(along) + rng.direction() * 0.3).normalized_or(UP);
            let normal = (normal - along * normal.dot(along)).normalized_or(UP);
            surfels.push(SourceSurfel {
                tangent: along, aspect: width / 0.03, closed: false,
                ..SourceSurfel::disc(p + UP * (0.012 * rng.unit()), normal, 0.03, color, Material::Needle)
            });
            p = p + along * 0.034;
            p.y = p.y.clamp(0.004, 0.035);
            angle += 0.55 * rng.signed();
        }
    }
    // Pebbles and shells, half sunk.
    for index in 0..150 {
        let shell = index % 4 == 0;
        let at = spot(&mut rng, if shell { 0.22 } else { 0.16 });
        let size = if shell { rng.range(0.012, 0.03) } else { 0.01 + 0.035 * rng.unit().powi(3) };
        let flat = if shell { 0.5 } else { rng.range(0.5, 0.8) };
        let shade = rng.range(0.7, 1.2);
        let color = if shell {
            [0.72 * shade, 0.62 * shade, 0.52 * shade]
        } else {
            let warm = rng.unit();
            [(0.17 + 0.14 * warm) * shade, (0.165 + 0.07 * warm) * shade, (0.16 + 0.02 * warm) * shade]
        };
        for part in 0..22 {
            let y = 1.0 - (part as f32 + 0.5) / 22.0 * 1.25;
            let ring = (1.0 - y * y).max(0.0).sqrt();
            let angle = part as f32 * 2.399_963;
            let out = Vec3::new(ring * angle.cos(), y, ring * angle.sin());
            let ribs = if shell { 0.8 + 0.2 * (angle * 5.0).sin() } else { 1.0 };
            let normal = Vec3::new(out.x, out.y / flat, out.z).normalized_or(UP);
            surfels.push(SourceSurfel::disc(at + Vec3::new(out.x, out.y * flat, out.z) * size, normal, size * 0.48, color.map(|c| c * ribs), Material::Rock));
        }
    }
    surfels
}

/// Covers the zero set of a distance field with one disc per surface cell.
///
/// The engine's adaptive sampler certifies its error everywhere, which costs
/// over a minute on a field with this many cuts. Here the LOD hierarchy does
/// the adapting, so uniform cells and a distance-pruned octree are enough.
pub fn sample_shell<E>(
    mut field: impl FnMut(Vec3) -> Result<f32, E>,
    half_extent: f32,
    center: Vec3,
    spacing: f32,
) -> Result<Vec<(Vec3, Vec3)>, E> {
    let mut shell = Vec::new();
    let mut stack = vec![(center, half_extent)];
    while let Some((cell, half)) = stack.pop() {
        let distance = field(cell)?;
        if distance.abs() > half * 3.0f32.sqrt() {
            continue;
        }
        if half * 2.0 > spacing {
            let quarter = half * 0.5;
            stack.extend((0..8).map(|corner| {
                let side = |bit: u32| if corner >> bit & 1 == 1 { quarter } else { -quarter };
                (cell + Vec3::new(side(0), side(1), side(2)), quarter)
            }));
            continue;
        }
        let mut gradient = |p: Vec3| -> Result<Vec3, E> {
            let mut along = |axis: Vec3| -> Result<f32, E> {
                let step = axis * (spacing * 0.1);
                Ok(field(p + step)? - field(p - step)?)
            };
            Ok(Vec3::new(
                along(Vec3::new(1.0, 0.0, 0.0))?,
                along(Vec3::new(0.0, 1.0, 0.0))?,
                along(Vec3::new(0.0, 0.0, 1.0))?,
            )
            .normalized_or(UP))
        };
        let mut point = cell - gradient(cell)? * distance;
        let normal = gradient(point)?;
        point = point - normal * field(point)?;
        // Accepting only points inside their own cell avoids duplicates.
        let offset = (point - cell).abs();
        if offset.x.max(offset.y).max(offset.z) <= half * 1.02 {
            shell.push((point, normal));
        }
    }
    Ok(shell)
}

/// A weathered stone gateway authored as CSG with the engine's own fields.
pub fn ruin(seed: u64) -> Result<Vec<SourceSurfel>, String> {
    let field = ruin_field(seed).map_err(|error| format!("ruin field is invalid: {error:?}"))?;
    let spacing = 12.0 / 512.0;
    let program = field.compile();
    let mut workspace = program.create_workspace();
    let distance = |p| program.sample_with_workspace(p, &mut workspace).map(|sample| sample.value);
    let shell = sample_shell(distance, 6.0, Vec3::new(0.0, 3.0, 0.0), spacing)
        .map_err(|error| format!("ruin sampling failed: {error:?}"))?;
    Ok(shell
        .into_iter()
        .map(|(p, face)| {
            // Courses of masonry, each block offset by half on alternate rows.
            let course = (p.y / 0.62).floor();
            let along = p.x + p.z + course * 0.5 * 1.15;
            let joint = (p.y / 0.62 - course).min(1.0 - (p.y / 0.62 - course)) * 0.62;
            let block = (along / 1.15 - (along / 1.15).floor()).min(1.0 - (along / 1.15 - (along / 1.15).floor())) * 1.15;
            let mortar = smoothstep(0.035, 0.012, joint.min(block));
            let grain = fbm3(p * 4.0, 5, seed as u32);
            let shade = (0.3 + 0.13 * grain) * (1.0 - 0.55 * mortar);
            let ivy = smoothstep(0.1, 0.34, fbm3(p * 1.1 + Vec3::new(5.0, 0.0, 0.0), 4, 17) + 0.2 * face.y)
                .max(smoothstep(0.75, 0.95, face.y) * 0.8);
            let stone = [shade * 1.05, shade, shade * 0.88];
            let moss = [0.05, 0.095, 0.022];
            let color = std::array::from_fn(|c| stone[c] + (moss[c] - stone[c]) * ivy);
            let position = p + face * (0.03 * grain + 0.05 * ivy * grain.abs() - 0.02 * mortar);
            let tilt = Vec3::new(fbm3(p * 9.0, 2, 51), fbm3(p * 9.0, 2, 52), fbm3(p * 9.0, 2, 53)) * 0.35;
            let normal = (face + tilt).normalized_or(face);
            let mut surfel = SourceSurfel::disc(position, normal, spacing * 0.72, color, Material::Rock);
            surfel.ao = 0.55 + 0.45 * smoothstep(-0.2, 2.2, p.y);
            surfel
        })
        .collect())
}

/// The distance field behind [`ruin`]; also its collider.
pub fn ruin_field(seed: u64) -> Result<FieldProgram, FieldError> {
    let mut rng = Rng::new(seed ^ 0x2017);
    let half_pi = std::f32::consts::FRAC_PI_2;
    let wall = FieldProgram::rounded_box(Vec3::new(0.0, 2.6, 0.0), Vec3::new(4.2, 3.6, 0.62), 0.09, 1)?;
    let mut field = wall;
    // Doorway: a passage with a barrel vault.
    let opening = FieldProgram::union(
        FieldProgram::rounded_box(Vec3::new(0.0, 0.6, 0.0), Vec3::new(1.35, 2.1, 2.0), 0.02, 1)?,
        FieldProgram::capsule(Vec3::new(0.0, 2.7, -3.0), Vec3::new(0.0, 2.7, 3.0), 1.37, 1)?,
    );
    field = FieldProgram::difference(field, opening, 1);
    // Buttresses.
    for x in [-3.6, -1.95, 1.95, 3.6] {
        let height = rng.range(1.9, 3.1);
        field = FieldProgram::union(
            field,
            FieldProgram::rounded_box(Vec3::new(x, height - 1.2, 0.0), Vec3::new(0.34, height, 1.0), 0.07, 1)?,
        );
    }
    // Collapse: tilted bites out of the parapet.
    for (x, y, size) in [(-4.0, 6.4, 1.7), (-2.2, 6.9, 1.1), (3.9, 5.4, 1.9), (2.3, 6.8, 0.9), (0.6, 7.0, 0.7)] {
        let bite = FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(size, size, 2.2), 0.05, 1)?
            .transformed(
                Vec3::new(x + rng.signed() * 0.3, y + rng.signed() * 0.3, 0.0),
                Vec3::new(rng.signed() * 0.4, rng.signed() * 0.4, half_pi * rng.unit()),
                1.0,
            )?;
        field = FieldProgram::difference(field, bite, 1);
    }
    // Fallen blocks.
    for _ in 0..9 {
        let size = rng.range(0.22, 0.5);
        let block = FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(size * 1.6, size, size), 0.05, 1)?
            .transformed(
                Vec3::new(rng.signed() * 4.6, size * 0.4, 1.4 + rng.unit() * 2.6),
                Vec3::new(rng.signed() * 0.5, rng.unit() * 6.0, rng.signed() * 0.5),
                1.0,
            )?;
        field = FieldProgram::union(field, block);
    }
    Ok(field)
}

/// Standing stone lantern with a self-lit core, for night scenes.
pub fn lantern() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    let mut ring = |y: f32, radius: f32, normal_y: f32, color: [f32; 3], material: Material, size: f32| {
        let count = (std::f32::consts::TAU * radius / (size * 1.1)).ceil().max(4.0) as usize;
        for index in 0..count {
            let angle = index as f32 / count as f32 * std::f32::consts::TAU;
            let outward = Vec3::new(angle.cos(), 0.0, angle.sin());
            // Six stone posts frame the flame; the light it throws knows them.
            let post = material == Material::Glow && (angle * 3.0).sin().abs() < 0.16;
            let (color, material) = if post { ([0.2, 0.19, 0.17], Material::Rock) } else { (color, material) };
            surfels.push(SourceSurfel::disc(
                outward * radius + UP * y,
                (outward + UP * normal_y).normalized_or(outward),
                size,
                color,
                material,
            ));
        }
    };
    let stone = [0.23, 0.22, 0.2];
    let size = 0.012;
    let mut y = -0.2f32;
    while y < 1.25 {
        let (radius, slope, glow) = match y {
            y if y < 0.12 => (0.2, 0.0, false),
            y if y < 0.72 => (0.075 + 0.02 * (y * 9.0).cos(), 0.0, false),
            y if y < 0.8 => (0.17, 0.2, false),
            y if y < 1.0 => (0.105, 0.0, true),
            y => (0.27 * (1.0 - (y - 1.0) / 0.26).max(0.02), 1.1, false),
        };
        if glow {
            ring(y, radius, slope, [1.0, 0.55, 0.18], Material::Glow, size);
        } else {
            ring(y, radius, slope, stone, Material::Rock, size);
        }
        y += size * 0.9;
    }
    // Horizontal ledges close the silhouette steps.
    for (y, inner, outer, up) in [(0.12, 0.06, 0.2, 1.0), (0.72, 0.06, 0.17, -1.0), (0.8, 0.1, 0.17, 1.0), (1.0, 0.1, 0.27, -1.0)] {
        let mut radius = inner;
        while radius <= outer {
            ring(y, radius, up * 50.0, stone, Material::Rock, size);
            radius += size;
        }
    }
    surfels
}

/// Boxes that make up the tea pavilion; also its collider. The origin is the
/// middle of the floor, the host kneels at +z and the guest at -z.
pub fn pavilion_boxes() -> Vec<(Vec3, Vec3)> {
    let table = super::hero::TABLE_TOP;
    vec![
        (Vec3::new(0.0, -0.4, 0.0), Vec3::new(1.5, 0.4, 1.6)),
        (Vec3::new(0.0, table - 0.02, 0.0), Vec3::new(0.46, 0.02, 0.27)),
        (Vec3::new(-0.38, table * 0.5 - 0.02, 0.0), Vec3::new(0.02, table * 0.5 - 0.02, 0.22)),
        (Vec3::new(0.38, table * 0.5 - 0.02, 0.0), Vec3::new(0.02, table * 0.5 - 0.02, 0.22)),
        (Vec3::new(-1.15, 1.25, 0.0), Vec3::new(0.026, 1.25, 0.026)),
        // Rather flatter than the paper, but good enough to land on.
        (Vec3::new(-0.75, 2.42, 0.0), Vec3::new(1.1, 0.12, 1.1)),
    ]
}

/// A low dais under a red paper umbrella, laid for two.
pub fn pavilion() -> Vec<SourceSurfel> {
    let mut surfels = Vec::new();
    let boxes = pavilion_boxes();
    let mut skin = |center: Vec3, half: Vec3, spacing: f32, paint: &dyn Fn(Vec3, Vec3) -> ([f32; 3], Material)| {
        for (normal, u, v) in [
            (UP, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
            (Vec3::new(1.0, 0.0, 0.0), UP, Vec3::new(0.0, 0.0, 1.0)),
            (Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), UP),
        ] {
            let (reach_u, reach_v, out) = (half.dot(u), half.dot(v), half.dot(normal));
            let (columns, rows) = ((reach_u * 2.0 / spacing).ceil() as usize, (reach_v * 2.0 / spacing).ceil() as usize);
            for (index, side) in (0..columns * rows).flat_map(|index| [(index, 1.0), (index, -1.0)]) {
                let a = ((index % columns) as f32 + 0.5) / columns as f32 * 2.0 - 1.0;
                let b = ((index / columns) as f32 + 0.5) / rows as f32 * 2.0 - 1.0;
                let p = center + normal * (out * side) + u * (a * reach_u) + v * (b * reach_v);
                let (color, material) = paint(p, normal * side);
                surfels.push(SourceSurfel::disc(p, normal * side, spacing * 0.85, color, material));
            }
        }
    };
    let grain = |p: Vec3, along: f32| 1.0 + 0.16 * fbm3(Vec3::new(p.x * 9.0, p.y * 30.0, p.z * 30.0) * along, 3, 5);
    skin(boxes[0].0, boxes[0].1, 0.0165, &|p, normal| {
        if normal.y > 0.5 && p.x.abs() < 1.36 && p.z.abs() < 1.46 {
            // Two straw mats with dark cloth borders.
            let seam = p.x.abs().min(1.36 - p.x.abs());
            let weave = 0.9 + 0.12 * (p.z * 380.0).sin() * (p.x * 90.0).sin() + 0.1 * fbm3(p * 6.0, 3, 8);
            return if seam < 0.032 { ([0.03, 0.05, 0.045], Material::Silk) } else { ([0.36 * weave, 0.35 * weave, 0.17 * weave], Material::Solid) };
        }
        let gap = ((p.y / 0.13).fract().abs() - 0.03).abs() < 0.03 && normal.y.abs() < 0.5;
        let shade = grain(p, 1.0) * if gap { 0.35 } else { 1.0 };
        ([0.2 * shade, 0.115 * shade, 0.055 * shade], Material::Solid)
    });
    for &(center, half) in &boxes[1..4] {
        skin(center, half, 0.0065, &|p, _| {
            let shade = grain(p, 1.0);
            ([0.075 * shade, 0.016 * shade, 0.012 * shade], Material::Metal)
        });
    }
    // Bamboo pole with its nodes.
    let pole = boxes[4].0;
    for index in 0..9000 {
        let (y, angle) = (2.62 * index as f32 / 9000.0, index as f32 * 2.399_963);
        let node = smoothstep(0.02, 0.0, ((y / 0.42).fract() - 0.5).abs() * 0.42);
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let shade = 1.0 - 0.45 * node;
        surfels.push(SourceSurfel::disc(
            Vec3::new(pole.x, y, pole.z) + out * (0.021 + 0.004 * node), out, 0.0085,
            [0.42 * shade, 0.33 * shade, 0.12 * shade], Material::Solid,
        ));
    }
    // Oiled paper on forty ribs: light glows through it.
    let (top, reach) = (Vec3::new(-0.75, 2.66, 0.0), 1.62f32);
    let count = 34_000;
    for index in 0..count {
        let r = reach * ((index as f32 + 0.5) / count as f32).sqrt();
        let angle = index as f32 * 2.399_963;
        let rib = (angle * 40.0 / std::f32::consts::TAU).rem_euclid(1.0) - 0.5;
        let sag = 0.012 * (1.0 - 4.0 * rib * rib) * (r / reach);
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let p = top + out * r - UP * (0.12 * r + 0.1 * r * r + sag);
        let normal = (UP + out * (0.12 + 0.2 * r)).normalized_or(UP);
        let ink = rib.abs() > 0.47 || r > reach - 0.02 || (r - 0.72 * reach).abs() < 0.012 || r < 0.09;
        let pale = (0.78..0.88).contains(&(r / reach));
        let color = if ink { [0.05, 0.02, 0.018] } else if pale { [0.72, 0.62, 0.5] } else { [0.56, 0.026, 0.022] };
        surfels.push(SourceSurfel {
            closed: false,
            shape: if ink { Shape::Disc } else { Shape::Sheer },
            // Oiled paper: the sky shows through a little, the sun more so.
            ao: if ink { 1.0 } else { 0.74 },
            ..SourceSurfel::disc(p, normal, 0.0125, color, Material::Silk)
        });
    }
    // Cushions for host and guest, and the guest's bowl.
    for z in [0.66f32, -0.66] {
        for index in 0..5200 {
            let (a, b) = ((index % 72) as f32 / 35.5 - 1.0, (index / 72) as f32 / 35.5 - 1.0);
            let puff = ((1.0 - a.powi(4)) * (1.0 - b.powi(4))).max(0.0).sqrt();
            let normal = Vec3::new(a.powi(3) * 1.2, 1.0, b.powi(3) * 1.2).normalized_or(UP);
            let stitch = a.abs().max(b.abs()) > 0.93;
            let color = if stitch { [0.7, 0.6, 0.4] } else { [0.05, 0.09, 0.22] };
            surfels.push(SourceSurfel::disc(Vec3::new(a * 0.24, 0.012 + 0.042 * puff, z + b * 0.24), normal, 0.0062, color, Material::Silk));
        }
    }
    surfels.extend(super::hero::tea_bowl().into_iter().map(|surfel| SourceSurfel {
        position: surfel.position + Vec3::new(0.05, super::hero::TABLE_TOP, -0.15),
        ..surfel
    }));
    surfels
}

// ------------------------------------------------------------------- garden

#[derive(Clone, Copy)]
enum Bloom {
    Tulip,
    Daisy,
    Rose,
    Spike,
}

/// One flower on its stem, some twenty surfels in all.
fn flower(surfels: &mut Vec<SourceSurfel>, rng: &mut Rng, base: Vec3, bloom: Bloom, height: f32, color: [f32; 3]) {
    let lean = Vec3::new(rng.signed(), 0.0, rng.signed()) * 0.08;
    let height = height * rng.range(0.88, 1.12);
    let up = (UP + lean).normalized_or(UP);
    let head = base + up * height;
    let green = |shade: f32| [0.045 * shade, 0.12 * shade, 0.025 * shade];
    let leaf = |p: Vec3, tangent: Vec3, normal: Vec3, radius: f32, aspect: f32, color: [f32; 3], material: Material| SourceSurfel {
        tangent,
        aspect,
        closed: false,
        shape: Shape::Leaf,
        flex: 0.1 * (p.y - base.y),
        ..SourceSurfel::disc(p, normal, radius, color, material)
    };
    for part in 0..3 {
        let t = (part as f32 + 0.5) / 3.0;
        surfels.push(SourceSurfel { shape: Shape::Disc, ..leaf(base + up * (height * t), up, lean.normalized_or(up.any_perpendicular()), height * 0.19, 0.09, green(1.0), Material::Needle) });
    }
    let spin = rng.unit() * std::f32::consts::TAU;
    for blade in 0..4 {
        let angle = spin + blade as f32 * 1.7;
        let out = Vec3::new(angle.cos(), 0.0, angle.sin());
        let along = (out * 0.55 + UP).normalized_or(UP);
        let normal = (out - UP * 0.55).normalized_or(out);
        let size = height * rng.range(0.24, 0.36);
        surfels.push(leaf(base + along * size + UP * 0.01, along, normal, size, 0.2, green(rng.range(0.7, 1.5)), Material::Needle));
    }
    let petal = |shade: f32| color.map(|c| (c * shade).min(1.0));
    match bloom {
        Bloom::Tulip => {
            for index in 0..7 {
                let angle = spin + index as f32 * 2.0944 + if index >= 3 { 1.05 } else { 0.0 };
                let out = Vec3::new(angle.cos(), 0.0, angle.sin());
                let along = (UP + out * 0.22).normalized_or(UP);
                surfels.push(leaf(head + out * 0.014 + UP * 0.022, along, (out - UP * 0.22).normalized_or(out), 0.027, 0.62, petal(0.8 + 0.05 * index as f32), Material::Petal));
            }
        }
        Bloom::Daisy => {
            for index in 0..11 {
                let angle = spin + index as f32 / 11.0 * std::f32::consts::TAU;
                let out = Vec3::new(angle.cos(), 0.05, angle.sin());
                surfels.push(leaf(head + out * 0.018, out.normalized_or(UP), (up + out * 0.1).normalized_or(UP), 0.014, 0.42, petal(1.0), Material::Petal));
            }
            surfels.push(SourceSurfel::disc(head + up * 0.004, up, 0.0085, [0.75, 0.42, 0.03], Material::Solid));
        }
        Bloom::Rose => {
            for index in 0..16 {
                let rank = (index as f32 + 0.5) / 16.0;
                let angle = spin + index as f32 * 2.399_963;
                let out = Vec3::new(angle.cos(), 0.0, angle.sin());
                let normal = (out * rank.sqrt() + UP * (1.05 - rank)).normalized_or(UP);
                surfels.push(SourceSurfel {
                    shape: Shape::Disc,
                    ..leaf(head + normal * (0.012 + 0.016 * rank), normal.any_perpendicular(), normal, 0.017, 0.8, petal(0.65 + 0.5 * rank), Material::Petal)
                });
            }
        }
        Bloom::Spike => {
            for index in 0..18 {
                let t = index as f32 / 18.0;
                let angle = spin + index as f32 * 2.399_963;
                let out = Vec3::new(angle.cos(), 0.25, angle.sin());
                let p = head + up * (0.17 * (t - 0.6)) + out * (0.014 * (1.0 - 0.7 * t));
                surfels.push(SourceSurfel { shape: Shape::Disc, ..leaf(p, UP, out.normalized_or(UP), 0.0125 * (1.0 - 0.4 * t), 0.8, petal(0.8 + 0.4 * t), Material::Petal) });
            }
        }
    }
}

/// Clipped box: small glossy leaves over a dark core, on any smooth shape.
fn clipped(
    surfels: &mut Vec<SourceSurfel>, rng: &mut Rng, count: usize, core: f32,
    at: impl Fn(f32, f32) -> (Vec3, Vec3),
) {
    for index in 0..count {
        let (p, normal) = at(rng.unit(), rng.unit());
        if index % 6 == 0 {
            surfels.push(SourceSurfel::disc(p - normal * 0.02, normal, core, [0.012, 0.028, 0.009], Material::Needle));
            continue;
        }
        let shade = rng.range(0.6, 1.5);
        let tilt = (normal + rng.direction() * 0.55).normalized_or(normal);
        let along = rng.direction();
        surfels.push(SourceSurfel {
            tangent: (along - tilt * along.dot(tilt)).normalized_or(tilt.any_perpendicular()),
            aspect: 0.6,
            closed: false,
            shape: Shape::Leaf,
            ..SourceSurfel::disc(p - normal * (0.014 * rng.unit()), tilt, 0.0125, [0.04 * shade, 0.105 * shade, 0.026 * shade], Material::Needle)
        });
    }
}

/// Cross-section of a low hedge with rounded shoulders: `v` runs up the outer
/// side, over the top and down the inner one. Returns offset and normal.
fn hedge(v: f32) -> (f32, f32, f32, f32) {
    let (half, top) = (0.085f32, 0.27f32);
    let side = 0.38;
    if v < side {
        (half, -0.25 + (top + 0.25 - half) * v / side, 1.0, 0.0)
    } else if v > 1.0 - side {
        (-half, -0.25 + (top + 0.25 - half) * (1.0 - v) / side, -1.0, 0.0)
    } else {
        let angle = (v - side) / (1.0 - 2.0 * side) * std::f32::consts::PI;
        (half * angle.cos(), top - half + half * angle.sin(), angle.cos(), angle.sin())
    }
}

/// Radius of the circle the curved borders are cut from.
pub const BORDER_RADIUS: f32 = 4.6;

/// A curved border, 3.6 m long and edged with clipped box. The circle's centre
/// lies towards -z; flowers rise towards the outside.
pub fn flower_border(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed);
    let mut surfels = Vec::new();
    let (length, half) = (3.6f32, 0.58f32);
    let bend = |s: f32, w: f32, y: f32| {
        let angle = s / BORDER_RADIUS;
        Vec3::new((BORDER_RADIUS + w) * angle.sin(), y, (BORDER_RADIUS + w) * angle.cos() - BORDER_RADIUS)
    };
    let turn = |s: f32, x: f32, y: f32, z: f32| {
        let (sin, cos) = (s / BORDER_RADIUS).sin_cos();
        Vec3::new(x * cos + z * sin, y, z * cos - x * sin)
    };
    for _ in 0..3600 {
        let (s, w) = (length * (rng.unit() - 0.5), half * rng.signed());
        let shade = rng.range(0.5, 1.2);
        let y = 0.13 + 0.012 * rng.signed();
        surfels.push(SourceSurfel::disc(bend(s, w, y), (UP + rng.direction() * 0.35).normalized_or(UP), 0.032, [0.05 * shade, 0.032 * shade, 0.021 * shade], Material::Rock));
    }
    // The hedge follows a rounded rectangle.
    let (long, wide) = (length * 0.5 - half, half);
    let around = 4.0 * long + std::f32::consts::TAU * wide;
    clipped(&mut surfels, &mut rng, 52_000, 0.03, |u, v| {
        let (offset, y, out, up) = hedge(v);
        let d = u * around;
        let straight = 2.0 * long;
        let curve = std::f32::consts::PI * wide;
        let (s, w, ns, nw) = if d < straight {
            (d - long, wide, 0.0, 1.0)
        } else if d < straight + curve {
            let a = (d - straight) / wide;
            (long + wide * a.sin(), wide * a.cos(), a.sin(), a.cos())
        } else if d < 2.0 * straight + curve {
            (long - (d - straight - curve), -wide, 0.0, -1.0)
        } else {
            let a = (d - 2.0 * straight - curve) / wide;
            (-long - wide * a.sin(), -wide * a.cos(), -a.sin(), -a.cos())
        };
        let p = bend(s + ns * offset, w + nw * offset, y);
        (p, turn(s, ns * out, up, nw * out).normalized_or(UP))
    });
    // Rows in drill order: low white edging, a ribbon of two colours winding
    // through the middle, tall spires at the back.
    let palettes = [
        ([0.85, 0.05, 0.3], [0.9, 0.86, 0.8], [0.3, 0.12, 0.62]),
        ([0.8, 0.03, 0.04], [0.92, 0.62, 0.05], [0.18, 0.2, 0.7]),
        ([0.9, 0.42, 0.55], [0.42, 0.04, 0.2], [0.55, 0.4, 0.85]),
    ];
    let (first, second, spire) = palettes[seed as usize % palettes.len()];
    let gap = 0.088;
    for row in 0..11 {
        let w = -0.44 + row as f32 * gap;
        let reach = long + (wide * wide - w * w).max(0.0).sqrt() - 0.12;
        let count = (2.0 * reach / gap) as i32;
        for index in 0..=count {
            let s = -reach + 2.0 * reach * (index as f32 + 0.5 * (row % 2) as f32) / (count as f32 + 0.5);
            let base = bend(s + 0.012 * rng.signed(), w + 0.012 * rng.signed(), 0.13);
            let ribbon = 0.02 + 0.17 * (s * 3.4).sin();
            let (bloom, height, color) = match w {
                w if w < -0.31 => (Bloom::Daisy, 0.17, [0.9, 0.89, 0.85]),
                w if w > 0.3 => (Bloom::Spike, 0.52, spire),
                w if w < ribbon => (Bloom::Tulip, 0.3, first),
                _ => (Bloom::Tulip, 0.34, second),
            };
            flower(&mut surfels, &mut rng, base, bloom, height, color);
        }
    }
    surfels
}

/// A round bed in concentric rings with a standard rose in the middle.
pub fn flower_round(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed);
    let mut surfels = Vec::new();
    let rim = 1.25f32;
    let ring = |angle: f32, r: f32, y: f32| Vec3::new(angle.cos() * r, y, angle.sin() * r);
    for index in 0..4200 {
        let (r, angle) = (rim * ((index as f32 + 0.5) / 4200.0).sqrt(), index as f32 * 2.399_963);
        let shade = rng.range(0.5, 1.2);
        surfels.push(SourceSurfel::disc(ring(angle, r, 0.12 + 0.12 * (1.0 - r / rim)), (UP + rng.direction() * 0.35).normalized_or(UP), 0.032, [0.05 * shade, 0.032 * shade, 0.021 * shade], Material::Rock));
    }
    clipped(&mut surfels, &mut rng, 46_000, 0.03, |u, v| {
        let (offset, y, out, up) = hedge(v);
        let angle = u * std::f32::consts::TAU;
        (ring(angle, rim + offset, y), Vec3::new(angle.cos() * out, up, angle.sin() * out))
    });
    let rings = [
        (1.09, Bloom::Daisy, 0.16, [0.9, 0.89, 0.85]), (1.0, Bloom::Daisy, 0.17, [0.92, 0.75, 0.2]),
        (0.9, Bloom::Tulip, 0.27, [0.85, 0.05, 0.3]), (0.81, Bloom::Tulip, 0.29, [0.88, 0.2, 0.42]),
        (0.72, Bloom::Tulip, 0.31, [0.92, 0.6, 0.68]), (0.62, Bloom::Tulip, 0.33, [0.9, 0.87, 0.82]),
        (0.51, Bloom::Spike, 0.42, [0.32, 0.14, 0.66]), (0.41, Bloom::Spike, 0.48, [0.24, 0.16, 0.72]),
        (0.3, Bloom::Rose, 0.4, [0.55, 0.012, 0.03]), (0.19, Bloom::Rose, 0.44, [0.6, 0.02, 0.04]),
    ];
    for (r, bloom, height, color) in rings {
        let count = (std::f32::consts::TAU * r / 0.09) as i32;
        for index in 0..count {
            let angle = (index as f32 + 0.15 * rng.signed()) / count as f32 * std::f32::consts::TAU;
            flower(&mut surfels, &mut rng, ring(angle, r, 0.12 + 0.12 * (1.0 - r / rim)), bloom, height, color);
        }
    }
    // The standard: a clipped ball on a bare stem, set with roses.
    for index in 0..900 {
        let y = 0.1 + index as f32 / 900.0;
        let angle = index as f32 * 2.399_963;
        surfels.push(SourceSurfel::disc(ring(angle, 0.021, y), ring(angle, 1.0, 0.0), 0.011, [0.16, 0.11, 0.07], Material::Bark));
    }
    let crown = Vec3::new(0.0, 1.32, 0.0);
    clipped(&mut surfels, &mut rng, 14_000, 0.04, |u, v| {
        let y = 1.0 - 2.0 * v;
        let out = ring(u * std::f32::consts::TAU, (1.0 - y * y).max(0.0).sqrt(), y);
        (crown + out * 0.33, out)
    });
    for index in 0..90 {
        let y = 1.0 - 2.0 * (index as f32 + 0.5) / 90.0;
        let out = ring(index as f32 * 2.399_963, (1.0 - y * y).max(0.0).sqrt(), y);
        for petal in 0..12 {
            let rank = (petal as f32 + 0.5) / 12.0;
            let around = out.any_perpendicular();
            let angle = petal as f32 * 2.399_963;
            let side = around * angle.cos() + out.cross(around) * angle.sin();
            let normal = (side * rank.sqrt() + out * (1.1 - rank)).normalized_or(out);
            let shade = 0.65 + 0.5 * rank;
            surfels.push(SourceSurfel { closed: false, ..SourceSurfel::disc(crown + out * 0.335 + normal * (0.01 + 0.018 * rank), normal, 0.017, [0.85 * shade, 0.16 * shade, 0.34 * shade], Material::Petal) });
        }
    }
    surfels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flower_beds_are_dense_and_stay_low() {
        for surfels in [flower_border(0), flower_border(1), flower_round(2)] {
            assert!((40_000..140_000).contains(&surfels.len()), "{}", surfels.len());
            assert!(surfels.iter().all(|surfel| (surfel.normal.length() - 1.0).abs() < 1.0e-3));
            assert!(surfels.iter().all(|surfel| (-0.4..1.8).contains(&surfel.position.y)));
        }
    }

    #[test]
    fn rocks_are_closed_star_shapes_with_outward_normals() {
        for seed in 0..4 {
            let rock = rock(seed, 6000);
            let outward = rock.iter().filter(|s| s.normal.dot(s.position) > 0.0).count();
            assert!(outward as f32 > 0.99 * rock.len() as f32);
            assert!(rock.iter().all(|s| (0.2..2.0).contains(&s.position.length())));
        }
    }

    #[test]
    fn crags_are_bedded_rock_whose_collider_matches_their_surfels() {
        for (seed, reach, height) in [(1, 1.5, 4.2), (2, 2.2, 1.7), (3, 0.8, 0.9)] {
            let crag = Crag::new(seed, reach, height);
            let skin = crag.skin(seed, 0.05);
            assert!(skin.len() > 1_500, "{}", skin.len());
            let off: Vec<f32> = skin.iter().map(|surfel| crag.distance(surfel.position).abs()).collect();
            assert!(off.iter().all(|off| *off < 0.03));
            // Mostly flat treads and upright faces, hardly anything between.
            let hard = skin.iter().filter(|surfel| !(0.45..0.8).contains(&surfel.normal.y.abs())).count();
            assert!(hard as f32 > 0.85 * skin.len() as f32, "{hard} of {}", skin.len());
        }
    }

    #[test]
    fn ruin_is_densely_covered() {
        let surfels = ruin(1).unwrap();
        assert!(surfels.len() > 20_000, "{}", surfels.len());
    }
}
