//! Non-tree assets: chiselled rocks, CSG ruins, and the engine's own teapot.

use crate::geometry::implicit::{FieldError, FieldProgram, Vec3};
use super::asset::{Material, SourceSurfel};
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

/// Covers the zero set of a distance field with one disc per surface cell.
///
/// The engine's adaptive sampler certifies its error everywhere, which costs
/// over a minute on a field with this many cuts. Here the LOD hierarchy does
/// the adapting, so uniform cells and a distance-pruned octree are enough.
fn sample_shell(field: &FieldProgram, half_extent: f32, center: Vec3, spacing: f32) -> Result<Vec<(Vec3, Vec3)>, FieldError> {
    let program = field.compile();
    let mut workspace = program.create_workspace();
    let mut shell = Vec::new();
    let mut stack = vec![(center, half_extent)];
    while let Some((cell, half)) = stack.pop() {
        let distance = program.sample_with_workspace(cell, &mut workspace)?.value;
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
        let mut gradient = |p: Vec3| -> Result<Vec3, FieldError> {
            let mut along = |axis: Vec3| -> Result<f32, FieldError> {
                let step = axis * (spacing * 0.1);
                Ok(program.sample_with_workspace(p + step, &mut workspace)?.value
                    - program.sample_with_workspace(p - step, &mut workspace)?.value)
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
        point = point - normal * field.sample(point)?.value;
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
    let shell = sample_shell(&field, 6.0, Vec3::new(0.0, 3.0, 0.0), spacing)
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

fn ruin_field(seed: u64) -> Result<FieldProgram, FieldError> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn ruin_is_densely_covered() {
        let surfels = ruin(1).unwrap();
        assert!(surfels.len() > 20_000, "{}", surfels.len());
    }
}
