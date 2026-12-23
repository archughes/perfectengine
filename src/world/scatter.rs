//! Deterministic instance placement.

use crate::geometry::implicit::Vec3;
use super::noise::{fbm2, hash3, Rng};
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
    pub flags: u32,
    pub padding: u32,
}

unsafe impl bytemuck::Zeroable for Instance {}
unsafe impl bytemuck::Pod for Instance {}

impl Instance {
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
                let up = Vec3::new(0.0, 1.0, 0.0).lerp(normal, follow).normalized_or(normal);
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
            let scale = rng.range(0.72, 1.25);
            if rng.unit() < 0.014 {
                place(&palette.snag, 0.15, scale, 0.1, &mut rng);
            } else if height + border > 58.0 {
                place(&palette.spruce, 0.2, scale * (1.0 - (height / 420.0).min(0.4)), 0.0, &mut rng);
            } else if wet > 0.42 && height < 24.0 && rng.unit() < 0.5 {
                place(&palette.willow, 0.15, scale, 0.05, &mut rng);
            } else if grove > 0.26 {
                place(&palette.birch, 0.12, scale, 0.05, &mut rng);
            } else if grove < -0.42 {
                place(&palette.cherry, 0.12, scale, 0.05, &mut rng);
            } else if rng.unit() < 0.16 {
                place(&palette.spruce, 0.2, scale * 0.9, 0.0, &mut rng);
            } else {
                place(&palette.oak, 0.2, scale, 0.05, &mut rng);
            }
        }
        planted
    })
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotate(q: [f32; 4], v: Vec3) -> Vec3 {
        let axis = Vec3::new(q[0], q[1], q[2]);
        let t = axis.cross(v) * 2.0;
        v + t * q[3] + axis.cross(t)
    }

    #[test]
    fn tilting_maps_the_up_axis_onto_the_surface_normal() {
        for yaw in [0.0, 1.0, 4.0] {
            let up = Vec3::new(0.3, 0.8, -0.4).normalized().unwrap();
            let instance = Instance::new(Vec3::ZERO, yaw, 1.0, 0, 0).tilted(up);
            let length: f32 = instance.rotation.iter().map(|c| c * c).sum();
            assert!((length - 1.0).abs() < 1.0e-5);
            assert!((rotate(instance.rotation, Vec3::new(0.0, 1.0, 0.0)) - up).length() < 1.0e-5);
        }
    }

    #[test]
    fn planting_is_deterministic_and_respects_the_clearing_and_the_sea() {
        let terrain = Terrain::generate(11, 256, 2048.0);
        let palette = Palette {
            oak: vec![1], birch: vec![2], spruce: vec![3], willow: vec![4],
            cherry: vec![5], snag: vec![6], bush: vec![7], rock: vec![8],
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
