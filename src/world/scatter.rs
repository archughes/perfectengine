//! Deterministic instance placement.

use crate::geometry::implicit::Vec3;
use super::noise::{fbm2, hash3, smoothstep, Rng};
use super::terrain::Terrain;

/// GPU instance record (48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Instance {
    pub position: [f32; 3],
    pub scale: f32,
    /// Unit quaternion (x, y, z, w).
    pub rotation: [f32; 4],
    /// Absolute index of the asset's root cluster.
    pub root: u32,
    pub seed: u32,
    /// Combination of the `Instance::*` flag constants.
    pub flags: u32,
    /// With `CUT`: index of the first cut record, and their number from bit 26.
    pub cuts: u32,
}

unsafe impl bytemuck::Zeroable for Instance {}
unsafe impl bytemuck::Pod for Instance {}

/// Rotates `v` by the unit quaternion `q`.
pub fn rotate(q: [f32; 4], v: Vec3) -> Vec3 {
    let axis = Vec3::new(q[0], q[1], q[2]);
    let t = axis.cross(v) * 2.0;
    v + t * q[3] + axis.cross(t)
}

/// Undoes [`rotate`].
pub fn unrotate(q: [f32; 4], v: Vec3) -> Vec3 {
    rotate([-q[0], -q[1], -q[2], q[3]], v)
}

impl Instance {
    /// Sheds leaves in autumn.
    pub const LEAFY: u32 = 1;
    /// Sheds petals in spring.
    pub const BLOSSOM: u32 = 2;
    /// Turns with the seasons but never goes bare.
    pub const KEEPS_LEAVES: u32 = 4;
    /// Rewritten every frame, with last frame's copy kept for motion vectors.
    pub const MOVING: u32 = 8;
    /// Hanging fabric: `seed` holds how far it curves away from straight.
    pub const CLOTH: u32 = 16;
    /// Only part of the asset is left; `cuts` says which.
    pub const CUT: u32 = 32;
    pub const HIDDEN: u32 = 64;
    /// An afterimage: see-through, and made of light.
    pub const GHOST: u32 = 128;
    /// One of the clouds, which only their own shadow cascade draws. The top
    /// byte is its opacity.
    pub const CLOUD: u32 = 256;
    /// Set in the seed of a cloud's inside; the rest is the cloud's own.
    pub const FILLING_SEED: u32 = 1 << 20;
    /// A body in the sky, which casts no shadow. `seed` says what kind, and the
    /// top byte how brightly it shines.
    pub const SKY: u32 = 4096;
    /// The top byte says how hard a tree was just shaken: it sheds leaves.
    pub const SHAKE_SHIFT: u32 = 24;

    pub fn new(position: Vec3, yaw: f32, scale: f32, root: u32, seed: u32) -> Self {
        Self {
            position: [position.x, position.y, position.z],
            scale,
            rotation: [0.0, (yaw * 0.5).sin(), 0.0, (yaw * 0.5).cos()],
            root,
            seed,
            ..Self::default()
        }
    }

    /// Additionally tips the instance so its up axis approaches `up`.
    pub fn tilted(mut self, up: Vec3) -> Self {
        // Shortest arc from +y to `up`, composed with the existing yaw.
        let axis = Vec3::new(up.z, 0.0, -up.x);
        let w = 1.0 + up.y;
        let norm = (axis.dot(axis) + w * w).sqrt();
        let (ax, az, aw) = (axis.x / norm, axis.z / norm, w / norm);
        let [_, by, _, bw] = self.rotation;
        self.rotation = [ax * bw - az * by, aw * by, az * bw + ax * by, aw * bw];
        self
    }
}

/// Root clusters of the asset families a landscape can be planted with.
#[derive(Clone, Debug, Default)]
pub struct Palette {
    pub oak: Vec<u32>,
    pub birch: Vec<u32>,
    pub spruce: Vec<u32>,
    pub willow: Vec<u32>,
    pub cherry: Vec<u32>,
    pub snag: Vec<u32>,
    pub bush: Vec<u32>,
    pub rock: Vec<u32>,
    pub pine: Vec<u32>,
    pub maple: Vec<u32>,
    pub cypress: Vec<u32>,
    pub beech: Vec<u32>,
    pub ancient: Vec<u32>,
    /// Sea stacks, outcrops and angular boulders, in that order.
    pub crag: Vec<u32>,
    /// Lengths of the line that high tide leaves on the beach.
    pub wrack: Vec<u32>,
}

/// Plants a forest on a jittered grid. `clearing` is (centre, radius) kept open.
pub fn plant(terrain: &Terrain, palette: &Palette, seed: u64, spacing: f32, clearing: (Vec3, f32)) -> Vec<Instance> {
    let count = (terrain.size / spacing) as i32;
    let rows: Vec<i32> = (0..count).collect();
    super::parallel_map(&rows, |&row| {
        let mut planted = Vec::new();
        for column in 0..count {
            let mut rng = Rng::new(hash3(column, row, 3, seed as u32) as u64);
            let x = (column as f32 + rng.unit()) * spacing - terrain.size * 0.5;
            let z = (row as f32 + rng.unit()) * spacing - terrain.size * 0.5;
            let (height, gx, gz) = terrain.sample(x, z);
            if height < -3.0 {
                continue;
            }
            let [sand, _, crag, _] = terrain.zones(x, z, height);
            // Ledges and dunes differ from the broad slope by more than roots hide.
            let height = if sand + crag > 0.0 { terrain.surface(x, z).0 } else { height };
            let normal = Vec3::new(-gx, 1.0, -gz).normalized_or(Vec3::new(0.0, 1.0, 0.0));
            let [wet, _, forest, _] = terrain.map(x, z);
            let slope = (gx * gx + gz * gz).sqrt();
            let from_clearing = ((x - clearing.0.x).powi(2) + (z - clearing.0.z).powi(2)).sqrt() / clearing.1;
            let yaw = rng.unit() * std::f32::consts::TAU;
            let roll = rng.unit();
            let instance_seed = rng.next_u64() as u32;
            let mut place = |family: &[u32], sink: f32, scale: f32, follow: f32, rng: &mut Rng| {
                if family.is_empty() {
                    return;
                }
                let mut up = Vec3::new(0.0, 1.0, 0.0).lerp(normal, follow);
                if follow < 0.2 {
                    // Nothing grows quite straight, least of all in sea wind.
                    let exposed = 0.02 + 0.13 * ((26.0 - height) / 20.0).clamp(0.0, 1.0);
                    up = up + Vec3::new(0.06 * rng.signed() + exposed, 0.0, 0.06 * rng.signed() + 0.4 * exposed);
                }
                let up = up.normalized_or(normal);
                planted.push(
                    Instance::new(
                        Vec3::new(x, height - sink * scale, z), yaw, scale,
                        family[rng.index(family.len())], instance_seed,
                    )
                    .tilted(up),
                );
            };
            // Rocks litter steep and high ground, and line the shore.
            let rocky = 0.012 + 0.16 * ((slope - 0.45) * 2.0).clamp(0.0, 1.0)
                + 0.05 * ((height - 110.0) / 50.0).clamp(0.0, 1.0)
                + if height < 2.0 { 0.05 } else { 0.0 };
            // Rounded boulders have no business on clean sand or fresh ledges.
            let rocky = rocky * (1.0 - 0.95 * (sand + crag).min(1.0));
            if rng.unit() < rocky && from_clearing > 0.6 {
                let scale = 0.35 + 2.2 * rng.unit().powi(4);
                place(&palette.rock, 0.3, scale, 0.8, &mut rng);
                continue;
            }
            if roll > forest || from_clearing < 1.0 || height < 2.5 {
                // Shrubs soften the forest edge.
                if height > 3.0 && slope < 0.7 && roll < forest * 1.5 + 0.02 && from_clearing > 0.75 {
                    let scale = rng.range(0.6, 1.2);
                    place(&palette.bush, 0.05, scale, 0.4, &mut rng);
                }
                continue;
            }
            // Species follow altitude and drainage, with noisy borders.
            let border = 26.0 * fbm2(x / 90.0, z / 90.0, 3, seed as u32 ^ 0xB0);
            let grove = fbm2(x / 70.0, z / 70.0, 2, seed as u32 ^ 0xB1);
            let stand = fbm2(x / 55.0, z / 55.0, 2, seed as u32 ^ 0xB2);
            // Every wood has its saplings and its elders.
            let scale = if rng.unit() < 0.2 { rng.range(0.34, 0.62) } else { rng.range(0.74, 1.36) };
            if rng.unit() < 0.02 {
                place(&palette.snag, 0.15, scale, 0.1, &mut rng);
            } else if height < 15.0 + 0.3 * border && wet < 0.4 || slope > 0.62 && rng.unit() < 0.6 {
                place(&palette.pine, 0.15, scale, 0.05, &mut rng);
            } else if height + border > 58.0 {
                place(&palette.spruce, 0.2, scale * (1.0 - (height / 420.0).min(0.4)), 0.0, &mut rng);
            } else if wet > 0.42 && height < 24.0 && rng.unit() < 0.5 {
                place(&palette.willow, 0.15, scale, 0.05, &mut rng);
            } else if stand > 0.5 {
                place(&palette.cypress, 0.1, scale, 0.0, &mut rng);
            } else if stand > 0.2 {
                place(&palette.beech, 0.15, scale, 0.03, &mut rng);
            } else if stand < -0.4 {
                place(&palette.maple, 0.1, scale, 0.1, &mut rng);
            } else if grove > 0.26 {
                place(&palette.birch, 0.12, scale, 0.05, &mut rng);
            } else if grove < -0.42 {
                place(&palette.cherry, 0.12, scale, 0.05, &mut rng);
            } else if rng.unit() < 0.16 {
                place(&palette.spruce, 0.2, scale * 0.9, 0.0, &mut rng);
            } else if rng.unit() < 0.06 {
                place(&palette.ancient, 0.15, scale.max(0.85), 0.05, &mut rng);
            } else {
                place(&palette.oak, 0.2, scale, 0.05, &mut rng);
            }
        }
        planted
    })
    .concat()
}

/// Dresses the coast: stacks in the surf, outcrops among the ledges, boulders
/// where they fell, and a drift line along the beaches.
pub fn dress_shore(terrain: &Terrain, palette: &Palette, seed: u64) -> Vec<Instance> {
    let [stack, slab, outcrop, block, chunk] = palette.crag[..] else { return Vec::new() };
    let half = terrain.size * 0.5;
    let grid = |spacing: f32, salt: i32, place: &(dyn Fn(f32, f32, f32, &mut Rng) -> Option<Instance> + Sync)| {
        let rows: Vec<i32> = (0..(terrain.size / spacing) as i32).collect();
        super::parallel_map(&rows, |&row| {
            (0..rows.len() as i32)
                .filter_map(|column| {
                    let mut rng = Rng::new(hash3(column, row, salt, seed as u32) as u64);
                    let (x, z) = ((column as f32 + rng.unit()) * spacing - half, (row as f32 + rng.unit()) * spacing - half);
                    place(x, z, terrain.height(x, z), &mut rng)
                })
                .collect::<Vec<_>>()
        })
        .concat()
    };
    let crag = |x: f32, z: f32, height: f32| terrain.zones(x, z, height)[2];
    // Beds keep their direction, so stacks turn only a little.
    let upright = |x: f32, z: f32, sink: f32, scale: f32, root: u32, rng: &mut Rng| {
        let y = terrain.surface(x, z).0 - sink * scale;
        Some(Instance::new(Vec3::new(x, y, z), 0.25 * rng.signed(), scale, root, rng.next_u64() as u32))
    };
    let mut placed = grid(6.5, 11, &|x, z, height, rng| {
        let rock = crag(x, z, height);
        let chance = rng.unit();
        if (-4.2..-0.4).contains(&height) && rock > 0.35 && chance < 0.13 {
            // Tall enough to stand clear of the water it stands in.
            let tower = height < -1.2 && rng.unit() < 0.35;
            let scale = rng.range(0.75, 1.15) * if tower { 1.9 } else { 1.0 } + 0.12 * -height;
            return upright(x, z, 0.3, scale, if rng.unit() < 0.6 { stack } else { slab }, rng);
        }
        ((0.4..6.5).contains(&height) && rock > 0.6 && chance < 0.16)
            .then(|| upright(x, z, 0.35, rng.range(0.55, 1.15), if rng.unit() < 0.7 { outcrop } else { slab }, rng))
            .flatten()
    });
    placed.extend(grid(2.6, 12, &|x, z, height, rng| {
        let rock = crag(x, z, height);
        if !(-1.6..2.6).contains(&height) || rng.unit() > 0.3 * smoothstep(0.08, 0.5, rock) {
            return None;
        }
        let scale = 0.3 + 0.95 * rng.unit().powi(3);
        let place = Vec3::new(x, terrain.surface(x, z).0 + 0.1 * scale, z);
        let up = (Vec3::new(0.0, 1.0, 0.0) + rng.direction() * 0.7).normalized_or(Vec3::new(0.0, 1.0, 0.0));
        let root = if rng.unit() < 0.5 { block } else { chunk };
        Some(Instance::new(place, rng.unit() * std::f32::consts::TAU, scale, root, rng.next_u64() as u32).tilted(up))
    }));
    placed.extend(grid(1.7, 13, &|x, z, height, rng| {
        const LINE: f32 = 0.86;
        let (_, gx, gz) = terrain.sample(x, z);
        let steep = gx * gx + gz * gz;
        if palette.wrack.is_empty() || (height - LINE).abs() > 0.9 * steep.sqrt() || !(0.0009..0.06).contains(&steep) {
            return None;
        }
        // Slide to the contour, then lie along it.
        let step = (LINE - height) / steep;
        let (x, z) = (x + gx * step, z + gz * step);
        let [sand, dune, ..] = terrain.zones(x, z, LINE);
        if sand < 0.75 || dune > 0.4 || (terrain.height(x, z) - LINE).abs() > 0.08 {
            return None;
        }
        // The line thins out and breaks off here and there.
        if fbm2(x / 13.0, z / 13.0, 2, seed as u32 ^ 0xB5) < -0.22 {
            return None;
        }
        let root = palette.wrack[rng.index(palette.wrack.len())];
        let place = Vec3::new(x, terrain.surface(x, z).0, z);
        let yaw = gx.atan2(gz) + 0.2 * rng.signed();
        Some(Instance::new(place, yaw, rng.range(0.8, 1.15), root, rng.next_u64() as u32).tilted(terrain.normal(x, z)))
    }));
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilting_maps_the_up_axis_onto_the_surface_normal() {
        for yaw in [0.0, 1.0, 4.0] {
            let up = Vec3::new(0.3, 0.8, -0.4).normalized().unwrap();
            let instance = Instance::new(Vec3::ZERO, yaw, 1.0, 0, 0).tilted(up);
            let length: f32 = instance.rotation.iter().map(|c| c * c).sum();
            assert!((length - 1.0).abs() < 1.0e-5);
            assert!((rotate(instance.rotation, Vec3::new(0.0, 1.0, 0.0)) - up).length() < 1.0e-5);
            assert!((unrotate(instance.rotation, up) - Vec3::new(0.0, 1.0, 0.0)).length() < 1.0e-5);
        }
    }

    #[test]
    fn planting_is_deterministic_and_respects_the_clearing_and_the_sea() {
        let terrain = Terrain::generate(11, 256, 2048.0);
        let palette = Palette {
            oak: vec![1], birch: vec![2], spruce: vec![3], willow: vec![4],
            cherry: vec![5], snag: vec![6], bush: vec![7], rock: vec![8],
            ..Palette::default()
        };
        let glade = terrain.find_glade(11);
        let forest = plant(&terrain, &palette, 11, 8.0, (glade, 25.0));
        assert_eq!(forest, plant(&terrain, &palette, 11, 8.0, (glade, 25.0)));
        assert!(forest.len() > 2_000, "{}", forest.len());
        for tree in forest.iter().filter(|instance| instance.root < 7) {
            let [x, y, z] = tree.position;
            assert!(y > 1.0);
            assert!(((x - glade.x).powi(2) + (z - glade.z).powi(2)).sqrt() >= 25.0);
        }
    }
}
