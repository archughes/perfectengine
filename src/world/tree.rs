//! Procedural trees.
//!
//! Broadleaf species grow by space colonization (Runions et al. 2007): the crown
//! volume is seeded with attraction points standing in for light and space, and
//! branches compete to reach them. Conifers grow as explicit drooping whorls.
//! Either way the result is a [`Skeleton`], whose limb radii follow the pipe
//! model (da Vinci's rule), and which is then skinned directly with oriented
//! surfels: bark ellipses along the limbs, one shaped surfel per leaf.
//!
//! Skeleton nodes are stored in birth order, so any prefix is a younger version
//! of the same tree. That is all the growth animation needs.

use crate::geometry::implicit::Vec3;
use super::asset::{Material, Shape, SourceSurfel};
use super::noise::{fbm3, hash3, smoothstep, value3, Rng};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Species {
    Oak,
    Birch,
    Spruce,
    Willow,
    Cherry,
    Snag,
    Bush,
}

impl Species {
    pub const ALL: [Self; 7] = [
        Self::Oak, Self::Birch, Self::Spruce, Self::Willow, Self::Cherry, Self::Snag, Self::Bush,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Oak => "oak",
            Self::Birch => "birch",
            Self::Spruce => "spruce",
            Self::Willow => "willow",
            Self::Cherry => "cherry",
            Self::Snag => "snag",
            Self::Bush => "bush",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|species| species.name() == name)
    }

    fn style(self) -> Style {
        let oak = Style {
            height: 13.0,
            crown_base: 0.22,
            crown_radius: 6.2,
            crown_power: [0.55, 0.6],
            attractors: 2600,
            influence: 4.5,
            kill: 0.85,
            step: 0.3,
            tropism: 0.12,
            wander: 0.22,
            tip_radius: 0.0066,
            pipe_exponent: 2.1,
            twig_length: 0.62,
            twig_gravity: 0.1,
            twigs_per_node: 3,
            leaves_per_meter: 58.0,
            leaf: Foliage::Leaf { size: 0.078, aspect: 0.55, color: [0.075, 0.15, 0.028] },
            bark: [0.13, 0.095, 0.065],
            bark_depth: 0.10,
        };
        match self {
            Self::Oak => oak,
            Self::Birch => Style {
                height: 14.0,
                crown_base: 0.3,
                crown_radius: 3.0,
                crown_power: [0.5, 0.9],
                attractors: 1500,
                influence: 3.5,
                kill: 0.75,
                tropism: 0.3,
                wander: 0.14,
                twig_length: 0.65,
                twig_gravity: 0.45,
                leaves_per_meter: 62.0,
                leaf: Foliage::Leaf { size: 0.052, aspect: 0.72, color: [0.11, 0.19, 0.035] },
                bark: [0.62, 0.6, 0.55],
                bark_depth: 0.025,
                pipe_exponent: 2.35,
                ..oak
            },
            Self::Willow => Style {
                height: 10.5,
                crown_base: 0.3,
                crown_radius: 5.0,
                crown_power: [0.4, 0.5],
                attractors: 1300,
                kill: 1.1,
                twig_length: 3.2,
                twig_gravity: 0.85,
                twigs_per_node: 1,
                leaves_per_meter: 34.0,
                leaf: Foliage::Leaf { size: 0.06, aspect: 0.2, color: [0.13, 0.2, 0.05] },
                bark: [0.15, 0.125, 0.09],
                bark_depth: 0.12,
                ..oak
            },
            Self::Cherry => Style {
                height: 7.0,
                crown_base: 0.24,
                crown_radius: 4.4,
                crown_power: [0.45, 0.55],
                attractors: 1500,
                influence: 3.5,
                kill: 0.62,
                step: 0.22,
                twig_length: 0.42,
                leaves_per_meter: 85.0,
                leaf: Foliage::Blossom { size: 0.03, color: [0.86, 0.5, 0.6] },
                bark: [0.085, 0.05, 0.045],
                bark_depth: 0.05,
                ..oak
            },
            Self::Snag => Style {
                height: 9.0,
                crown_radius: 3.2,
                attractors: 160,
                kill: 1.1,
                wander: 0.5,
                tip_radius: 0.013,
                twigs_per_node: 1,
                leaves_per_meter: 0.0,
                leaf: Foliage::None,
                bark: [0.24, 0.22, 0.2],
                bark_depth: 0.16,
                ..oak
            },
            Self::Bush => Style {
                height: 1.7,
                crown_base: 0.05,
                crown_radius: 1.25,
                crown_power: [0.4, 0.5],
                attractors: 520,
                influence: 1.1,
                kill: 0.2,
                step: 0.09,
                tip_radius: 0.003,
                twig_length: 0.18,
                leaves_per_meter: 105.0,
                leaf: Foliage::Leaf { size: 0.032, aspect: 0.6, color: [0.06, 0.125, 0.03] },
                ..oak
            },
            Self::Spruce => Style {
                height: 19.0,
                crown_base: 0.1,
                crown_radius: 3.6,
                wander: 0.04,
                tip_radius: 0.0045,
                pipe_exponent: 2.25,
                leaves_per_meter: 24.0,
                leaf: Foliage::Needle { size: 0.085, color: [0.028, 0.068, 0.03] },
                bark: [0.15, 0.1, 0.075],
                bark_depth: 0.08,
                ..oak
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Foliage {
    None,
    Leaf { size: f32, aspect: f32, color: [f32; 3] },
    Blossom { size: f32, color: [f32; 3] },
    Needle { size: f32, color: [f32; 3] },
}

#[derive(Clone, Copy, Debug)]
struct Style {
    height: f32,
    /// Fraction of the height below which there is only trunk.
    crown_base: f32,
    crown_radius: f32,
    /// Crown profile `t^a * (1-t)^b` exponents, bottom and top.
    crown_power: [f32; 2],
    attractors: usize,
    influence: f32,
    kill: f32,
    step: f32,
    tropism: f32,
    wander: f32,
    tip_radius: f32,
    pipe_exponent: f32,
    twig_length: f32,
    twig_gravity: f32,
    twigs_per_node: usize,
    leaves_per_meter: f32,
    leaf: Foliage,
    bark: [f32; 3],
    bark_depth: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub position: Vec3,
    /// Index of the parent joint; the root points at itself.
    pub parent: u32,
    pub radius: f32,
    /// Carries foliage.
    pub twig: bool,
    /// Stable identity: the same shoot keeps its leaves at every age.
    pub key: u32,
}

/// A branching structure whose joints are ordered by birth: `parent < index`.
#[derive(Clone, Debug)]
pub struct Skeleton {
    pub joints: Vec<Joint>,
    style: Style,
    species: Species,
    seed: u64,
}

impl Skeleton {
    pub fn grow(species: Species, seed: u64) -> Self {
        let style = species.style();
        let mut rng = Rng::new(seed ^ ((species as u64) << 32));
        let scale = rng.range(0.85, 1.15);
        let mut skeleton = Self { joints: Vec::new(), style, species, seed };
        skeleton.push(Vec3::ZERO, 0, false);
        if species == Species::Spruce {
            skeleton.grow_whorls(&mut rng);
        } else {
            skeleton.colonize(&mut rng);
            skeleton.sprout_twigs();
        }
        for joint in &mut skeleton.joints {
            joint.position = joint.position * scale;
        }
        skeleton.assign_radii();
        skeleton
    }

    fn push(&mut self, position: Vec3, parent: usize, twig: bool) -> usize {
        // Wood is keyed by birth order, shoots by their parent and sibling rank.
        let key = if twig {
            let sibling = self.joints[parent + 1..].iter().rev().take(64).filter(|j| j.parent == parent as u32).count();
            hash3(self.joints[parent].key as i32, sibling as i32, 1, self.seed as u32)
        } else {
            self.joints.len() as u32
        };
        self.joints.push(Joint { position, parent: parent as u32, radius: 0.0, twig, key });
        self.joints.len() - 1
    }

    fn colonize(&mut self, rng: &mut Rng) {
        let style = self.style;
        let base = style.height * style.crown_base;
        let peak = {
            let [a, b] = style.crown_power;
            let t = a / (a + b);
            t.powf(a) * (1.0 - t).powf(b)
        };
        let mut attractors: Vec<Vec3> = Vec::with_capacity(style.attractors);
        while attractors.len() < style.attractors {
            let t = rng.unit();
            let [a, b] = style.crown_power;
            let radius = style.crown_radius * t.powf(a) * (1.0 - t).powf(b) / peak;
            // Bias towards the crown surface, where the light is.
            let ring = radius * rng.unit().powf(0.42);
            let angle = rng.unit() * std::f32::consts::TAU;
            let p = Vec3::new(ring * angle.cos(), base + t * (style.height - base), ring * angle.sin());
            // Noise carves the envelope into separate leaf masses.
            if value3(p * (2.4 / style.crown_radius) + Vec3::new(self.seed as f32 % 97.0, 0.0, 0.0), 0, 11) > -0.28 {
                attractors.push(p);
            }
        }

        // Trunk: climb to the crown base with a gentle lean.
        let lean = rng.unit() * std::f32::consts::TAU;
        let mut heading = Vec3::new(lean.cos() * 0.12, 1.0, lean.sin() * 0.12);
        let mut tip = 0;
        while self.joints[tip].position.y < base {
            heading = (heading + rng.direction() * (style.wander * 0.35) + UP * 0.08).normalized_or(UP);
            tip = self.push(self.joints[tip].position + heading * style.step, tip, false);
        }

        // (nearest joint, squared distance) per attractor, updated incrementally:
        // only joints born in the last round can improve it.
        let mut nearest = vec![(0usize, f32::INFINITY); attractors.len()];
        let mut fresh = 0;
        for _ in 0..400 {
            let born = self.joints.len();
            for (attractor, best) in attractors.iter().zip(&mut nearest) {
                for index in fresh..born {
                    let delta = *attractor - self.joints[index].position;
                    let distance = delta.dot(delta);
                    if distance < best.1 {
                        *best = (index, distance);
                    }
                }
            }
            fresh = born;
            let mut index = 0;
            while index < attractors.len() {
                if nearest[index].1 < style.kill * style.kill {
                    attractors.swap_remove(index);
                    nearest.swap_remove(index);
                } else {
                    index += 1;
                }
            }

            let mut pull = vec![Vec3::ZERO; born];
            let mut pulled = false;
            for (attractor, &(joint, distance)) in attractors.iter().zip(&nearest) {
                if distance < style.influence * style.influence {
                    pull[joint] = pull[joint]
                        + (*attractor - self.joints[joint].position) / distance.sqrt().max(1.0e-4);
                    pulled = true;
                }
            }
            if !pulled {
                break;
            }
            for (joint, sum) in pull.into_iter().enumerate() {
                if sum == Vec3::ZERO {
                    continue;
                }
                let parent = self.joints[joint];
                let previous = (parent.position
                    - self.joints[parent.parent as usize].position)
                    .normalized_or(UP);
                let direction = (sum.normalized_or(UP)
                    + previous * 0.35
                    + UP * style.tropism
                    + rng.direction() * style.wander)
                    .normalized_or(UP);
                let position = parent.position + direction * style.step;
                // Two attractors pulling symmetrically would respawn the same
                // child forever; refuse near-duplicates.
                let crowded = self.joints[born.min(joint + 1)..]
                    .iter()
                    .any(|other| {
                        let delta = other.position - position;
                        delta.dot(delta) < (style.step * 0.45).powi(2)
                    });
                if !crowded {
                    self.push(position, joint, false);
                }
            }
            if self.joints.len() == born {
                break;
            }
        }
    }

    /// Adds the fine leafy shoots space colonization is too coarse to resolve.
    fn sprout_twigs(&mut self) {
        let style = self.style;
        let woody = self.joints.len();
        // Joints far from any tip are structural wood and stay bare.
        let mut tip_distance = vec![0u32; woody];
        for index in (1..woody).rev() {
            let parent = self.joints[index].parent as usize;
            tip_distance[parent] = tip_distance[parent].max(tip_distance[index] + 1);
        }
        let segments = (style.twig_length / 0.16).ceil().max(2.0) as usize;
        for index in 1..woody {
            if tip_distance[index] > 9 {
                continue;
            }
            let base = self.joints[index];
            let along = (base.position - self.joints[base.parent as usize].position).normalized_or(UP);
            let side = along.any_perpendicular();
            let other = along.cross(side);
            let rng = &mut Rng::new(self.seed ^ (base.key as u64) << 20);
            for _ in 0..style.twigs_per_node {
                let angle = rng.unit() * std::f32::consts::TAU;
                let mut heading = (along * 0.65 + side * angle.cos() + other * angle.sin()).normalized_or(UP);
                let length = style.twig_length * rng.range(0.55, 1.15) / segments as f32;
                let mut tip = index;
                for segment in 0..segments {
                    let sag = style.twig_gravity * (0.35 + segment as f32 / segments as f32);
                    heading = (heading + rng.direction() * 0.16 - UP * sag).normalized_or(UP);
                    let next = self.joints[tip].position + heading * length;
                    if next.y < 0.12 {
                        break;
                    }
                    tip = self.push(next, tip, true);
                }
            }
        }
    }

    fn grow_whorls(&mut self, rng: &mut Rng) {
        let style = self.style;
        let mut tip = 0;
        let mut trunk = vec![0usize];
        while self.joints[tip].position.y < style.height {
            let drift = Vec3::new(rng.signed(), 0.0, rng.signed()) * (style.wander * 0.35);
            tip = self.push(self.joints[tip].position + UP * style.step + drift * style.step, tip, false);
            trunk.push(tip);
        }
        let mut spin = 0.0f32;
        for &joint in &trunk {
            let t = self.joints[joint].position.y / style.height;
            if t < style.crown_base || t > 0.995 {
                continue;
            }
            let crown = (t - style.crown_base) / (1.0 - style.crown_base);
            let reach = style.crown_radius
                * (1.0 - crown).powf(0.85)
                * smoothstep(-0.12, 0.12, crown);
            for _ in 0..3 {
                spin += 2.399_963;
                let length = reach * rng.range(0.65, 1.1) + 0.18;
                let outward = Vec3::new(spin.cos(), 0.0, spin.sin());
                // Lower boughs sag under their own weight, upper ones reach up.
                let mut slope = 0.55 * crown - 0.18 + rng.signed() * 0.1;
                let steps = (length / 0.24).ceil() as usize;
                let mut bough = joint;
                for step in 0..steps {
                    let s = step as f32 / steps as f32;
                    slope += if s < 0.6 { -0.055 } else { 0.07 };
                    let heading = (outward + UP * slope + rng.direction() * 0.07).normalized_or(outward);
                    bough = self.push(self.joints[bough].position + heading * 0.24, bough, s > 0.12);
                    if s < 0.1 {
                        continue;
                    }
                    let side = heading.cross(UP).normalized_or(outward);
                    for sign in [-1.0, 1.0] {
                        let mut twig = bough;
                        let twig_length = (0.62 * (1.0 - s) + 0.14) * length.min(2.0) * rng.range(0.4, 0.72);
                        let count = (twig_length / 0.17).ceil() as usize;
                        for _ in 0..count {
                            let turn = (side * sign + heading * 0.75 - UP * 0.16 + rng.direction() * 0.16)
                                .normalized_or(side);
                            twig = self.push(self.joints[twig].position + turn * 0.17, twig, true);
                        }
                    }
                }
            }
        }
    }

    /// Pipe model: a limb's cross-section carries the sum of everything above it.
    fn assign_radii(&mut self) {
        let exponent = self.style.pipe_exponent;
        let mut load = vec![0.0f32; self.joints.len()];
        for index in (0..self.joints.len()).rev() {
            if load[index] == 0.0 {
                load[index] = self.style.tip_radius.powf(exponent);
            }
            self.joints[index].radius = load[index].powf(1.0 / exponent);
            if index > 0 {
                let parent = self.joints[index].parent as usize;
                load[parent] += load[index];
            }
        }
    }

    pub fn height(&self) -> f32 {
        self.joints.iter().map(|joint| joint.position.y).fold(0.0, f32::max)
    }

    /// The same tree at an earlier age in (0, 1]: fewer joints, thinner limbs.
    pub fn at_age(&self, age: f32) -> Self {
        let mut young = self.clone();
        let woody = self.joints.iter().filter(|joint| !joint.twig).count();
        if self.species == Species::Spruce {
            // Whorls are emitted bottom-up; ageing a conifer is a uniform scale
            // combined with a shorter leader.
            for joint in &mut young.joints {
                joint.position = joint.position * age.max(0.02);
                joint.radius *= age.max(0.02);
            }
            return young;
        }
        let keep = ((woody as f32 * age.clamp(0.0, 1.0).powf(1.6)) as usize).clamp(2, woody);
        // Wood precedes shoots and parents precede children, so a prefix is a
        // valid younger tree; its tips then leaf out for themselves.
        young.joints.truncate(keep);
        if keep == woody {
            young.joints.clone_from(&self.joints);
        } else {
            young.sprout_twigs();
        }
        young.assign_radii();
        young
    }

    /// Covers the skeleton with oriented surfels.
    pub fn skin(&self) -> Vec<SourceSurfel> {
        let mut rng = Rng::new(self.seed ^ 0x5EED_BA5E);
        let mut surfels = Vec::new();
        self.skin_limbs(&mut rng, &mut surfels);
        let first_leaf = surfels.len();
        self.skin_foliage(&mut surfels);
        bake_canopy_occlusion(&mut surfels, first_leaf);
        surfels
    }

    fn flex(&self, position: Vec3, radius: f32, height: f32) -> f32 {
        let rise = (position.y / height).clamp(0.0, 1.0);
        let thin = 1.0 - (radius / self.joints[0].radius).sqrt().min(1.0);
        rise.powf(1.4) * (0.2 + 0.8 * thin * thin)
    }

    fn skin_limbs(&self, rng: &mut Rng, surfels: &mut Vec<SourceSurfel>) {
        let count = self.joints.len();
        // The thickest child continues its parent's limb; every other child
        // starts a new limb rooted inside the parent.
        let mut heir = vec![usize::MAX; count];
        for index in 1..count {
            let parent = self.joints[index].parent as usize;
            if heir[parent] == usize::MAX || self.joints[heir[parent]].radius < self.joints[index].radius {
                heir[parent] = index;
            }
        }
        let height = self.height();
        let mut limb: Vec<(Vec3, f32)> = Vec::new();
        for start in 0..count {
            let parent = self.joints[start].parent as usize;
            if start != 0 && heir[parent] == start {
                continue;
            }
            limb.clear();
            if start != 0 {
                limb.push((self.joints[parent].position, self.joints[start].radius));
            }
            let mut index = start;
            while index != usize::MAX {
                limb.push((self.joints[index].position, self.joints[index].radius));
                index = heir[index];
            }
            self.skin_limb(&limb, start == 0, height, rng, surfels);
        }
    }

    fn skin_limb(
        &self,
        limb: &[(Vec3, f32)],
        is_trunk: bool,
        height: f32,
        rng: &mut Rng,
        surfels: &mut Vec<SourceSurfel>,
    ) {
        if limb.len() < 2 {
            return;
        }
        let mut frame = (limb[1].0 - limb[0].0).normalized_or(UP).any_perpendicular();
        let mut travelled = 0.0;
        for segment in 0..limb.len() - 1 {
            let (p1, r1) = limb[segment];
            let (p2, r2) = limb[segment + 1];
            let p0 = if segment > 0 { limb[segment - 1].0 } else { p1 * 2.0 - p2 };
            let p3 = limb.get(segment + 2).map_or(p2 * 2.0 - p1, |joint| joint.0);
            let length = (p2 - p1).length();
            let radius = (r1 + r2) * 0.5;
            // Twig surfels stretch along the limb; trunk surfels stay round
            // enough to carry bark relief.
            let across = (radius * 0.75).clamp(0.0025, 0.015);
            let along = (across * 2.2).max(if radius < 0.012 { 0.034 } else { 0.012 }).min(length);
            let rings = (length / (along * 1.05)).ceil() as usize;
            for ring in 0..rings {
                let t = (ring as f32 + 0.5 + 0.3 * rng.signed()) / rings as f32;
                let (center, tangent) = catmull_rom(p0, p1, p2, p3, t);
                let axis = tangent.normalized_or(UP);
                frame = (frame - axis * frame.dot(axis)).normalized_or(axis.any_perpendicular());
                let side = axis.cross(frame);
                let limb_radius = r1 + (r2 - r1) * t;
                let distance = travelled + t * length;
                let twist = rng.unit() * std::f32::consts::TAU;
                // Root flare: buttresses that die out within a metre.
                let reach = if is_trunk { (-center.y / (limb_radius * 2.6)).exp() } else { 0.0 };
                let girth = limb_radius * (1.0 + 1.25 * reach);
                let around = ((std::f32::consts::TAU * girth / (across * 1.1)).ceil() as usize).max(3);
                for step in 0..around {
                    let angle = twist + (step as f32 + 0.3 * rng.signed()) / around as f32 * std::f32::consts::TAU;
                    let radial = frame * angle.cos() + side * angle.sin();
                    let (offset, slope, crevice) = self.bark_relief(center, radial, distance, angle, limb_radius);
                    let mut spread = limb_radius + offset;
                    let mut normal = radial;
                    if is_trunk {
                        let lobes = 0.55 + 0.45 * (angle * 5.0 + self.seed as f32).sin();
                        spread += limb_radius * 1.25 * reach * lobes;
                        normal = (radial + axis * (0.9 * reach)).normalized_or(radial);
                    }
                    let circumferential = axis.cross(radial);
                    let normal = (normal - circumferential * slope).normalized_or(normal);
                    surfels.push(SourceSurfel {
                        position: center + radial * spread,
                        normal,
                        tangent: axis,
                        radius: along,
                        aspect: (across / along).clamp(0.05, 1.0),
                        color: self.bark_color(center, distance, angle, crevice, limb_radius),
                        material: Material::Bark,
                        shape: Shape::Disc,
                        closed: true,
                        flex: self.flex(center, limb_radius, height),
                        ao: 1.0 - 0.65 * crevice,
                    });
                }
            }
            if radius > 0.035 {
                // Heartwood just under the bark plugs any pinhole between plates.
                let core = radius * (0.93 - 1.5 * self.style.bark_depth);
                let axis = (p2 - p1).normalized_or(UP);
                // The rings left `frame` square to the curve, not to the chord.
                let across = (frame - axis * frame.dot(axis)).normalized_or(axis.any_perpendicular());
                let side = axis.cross(across);
                let size = (radius * 0.55).max(length * 0.4);
                for step in 0..10 {
                    let angle = step as f32 * std::f32::consts::TAU / 10.0;
                    let radial = across * angle.cos() + side * angle.sin();
                    for along in [0.25, 0.75] {
                        let center = p1.lerp(p2, along);
                        surfels.push(SourceSurfel {
                            position: center + radial * core,
                            normal: radial,
                            tangent: axis,
                            radius: size,
                            aspect: (radius * 0.4 / size).clamp(0.05, 1.0),
                            color: self.bark_color(center, travelled, angle, 0.3, radius),
                            material: Material::Bark,
                            shape: Shape::Disc,
                            closed: true,
                            flex: self.flex(center, radius, height),
                            ao: 0.7,
                        });
                    }
                }
            }
            travelled += length;
        }
    }

    /// Returns (radial offset, circumferential slope, crevice darkness).
    fn bark_relief(&self, center: Vec3, radial: Vec3, distance: f32, angle: f32, radius: f32) -> (f32, f32, f32) {
        let depth = self.style.bark_depth * radius.min(0.35);
        if depth < 4.0e-4 {
            return (0.0, 0.0, 0.0);
        }
        let ridge = |angle: f32| {
            // Furrows run along the limb: high frequency around it, low along it.
            let around = (radius * 34.0).clamp(3.0, 14.0);
            let p = Vec3::new(angle.cos() * around, distance * 2.6, angle.sin() * around);
            let warp = fbm3(center * 3.0 + radial, 2, 5) * 1.4;
            1.0 - fbm3(p + Vec3::new(warp, 0.0, warp), 3, 23).abs() * 2.6
        };
        let here = ridge(angle).clamp(-0.4, 1.0);
        let step = 0.05;
        let slope = (ridge(angle + step) - ridge(angle - step)) * depth / (2.0 * step * radius);
        (depth * (here - 0.6), slope.clamp(-1.2, 1.2), (0.75 - here).clamp(0.0, 1.0))
    }

    fn bark_color(&self, center: Vec3, distance: f32, angle: f32, crevice: f32, radius: f32) -> [f32; 3] {
        let mottle = 1.0 + 0.3 * fbm3(center * 5.0 + Vec3::new(angle.cos(), distance * 2.0, angle.sin()), 3, 41);
        let mut color = self.style.bark.map(|c| c * mottle * (1.0 - 0.6 * crevice));
        if self.species == Species::Birch {
            // Dark lenticels: thin horizontal dashes, plus a dark craggy foot.
            let dash = value3(Vec3::new(angle.cos() * 2.2, distance * 17.0, angle.sin() * 2.2), 0, 77);
            let foot = smoothstep(1.4, 0.2, center.y + 0.5 * dash);
            let dark = smoothstep(0.42, 0.6, dash).max(foot).max(smoothstep(0.035, 0.012, radius));
            color = [
                color[0] * (1.0 - dark) + 0.055 * dark,
                color[1] * (1.0 - dark) + 0.045 * dark,
                color[2] * (1.0 - dark) + 0.04 * dark,
            ];
        } else if radius > 0.05 {
            // Moss and lichen settle on one side of the lower trunk.
            let moss = smoothstep(0.1, 0.5, fbm3(center * 2.0 + Vec3::new(0.0, 0.0, angle.sin()), 3, 91) + 0.35 * angle.cos())
                * smoothstep(4.5, 0.3, center.y);
            color = [
                color[0] * (1.0 - moss) + 0.06 * moss,
                color[1] * (1.0 - moss) + 0.1 * moss,
                color[2] * (1.0 - moss) + 0.025 * moss,
            ];
        }
        color
    }

    fn skin_foliage(&self, surfels: &mut Vec<SourceSurfel>) {
        let height = self.height();
        let (size, aspect, color, material, shape) = match self.style.leaf {
            Foliage::None => return,
            Foliage::Leaf { size, aspect, color } => (size, aspect, color, Material::Leaf, Shape::Leaf),
            Foliage::Blossom { size, color } => (size, 0.95, color, Material::Petal, Shape::Disc),
            Foliage::Needle { size, color } => (size, 0.42, color, Material::Needle, Shape::NeedleSpray),
        };
        let crown_center = Vec3::new(0.0, height * 0.6, 0.0);
        for index in 1..self.joints.len() {
            let joint = self.joints[index];
            if !joint.twig {
                continue;
            }
            let start = self.joints[joint.parent as usize].position;
            let span = joint.position - start;
            let along = span.normalized_or(UP);
            let rng = &mut Rng::new(self.seed ^ 0x1EAF ^ (joint.key as u64) << 16);
            let expected = span.length() * self.style.leaves_per_meter;
            let count = expected as usize + usize::from(rng.unit() < expected.fract());
            let side = along.any_perpendicular();
            let other = along.cross(side);
            for leaf in 0..count {
                let at = start + span * ((leaf as f32 + rng.unit()) / count as f32);
                // Phyllotaxis: successive leaves turn by the golden angle.
                let angle = (joint.key % 1024 * 7 + leaf as u32) as f32 * 2.399_963 + rng.signed() * 0.5;
                let outward = side * angle.cos() + other * angle.sin();
                let (tangent, bias) = match shape {
                    Shape::NeedleSpray => (along * 0.9 + outward * 0.55 + UP * 0.1, UP * 0.9),
                    _ => (
                        along * 0.45 + outward - UP * (0.25 + self.style.twig_gravity * 0.8),
                        UP * 0.75 + (at - crown_center).normalized_or(UP) * 0.55,
                    ),
                };
                let tangent = (tangent + rng.direction() * 0.25).normalized_or(outward);
                let normal = bias + rng.direction() * 0.62;
                let normal = (normal - tangent * normal.dot(tangent)).normalized_or(tangent.any_perpendicular());
                let leaf_size = size * rng.range(0.7, 1.2);
                let tint = rng.range(0.72, 1.28);
                let warmth = 1.0 + rng.signed() * 0.18;
                surfels.push(SourceSurfel {
                    position: at + tangent * leaf_size * 0.85,
                    normal,
                    tangent,
                    radius: leaf_size,
                    aspect,
                    color: [color[0] * tint * warmth, color[1] * tint, color[2] * tint / warmth],
                    material,
                    shape,
                    closed: false,
                    flex: (self.flex(at, joint.radius, height) + 0.12).min(1.0),
                    ao: 1.0,
                });
            }
        }
    }
}

fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> (Vec3, Vec3) {
    let a = p1 * 2.0;
    let b = p2 - p0;
    let c = p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3;
    let d = p1 * 3.0 - p0 - p2 * 3.0 + p3;
    (
        (a + (b + (c + d * t) * t) * t) * 0.5,
        (b + (c * 2.0 + d * (3.0 * t)) * t) * 0.5,
    )
}

/// Marches a coarse foliage-density grid so that the crown's interior is dark
/// and its shell is bright. Baked once, stored in the surfel's AO byte.
fn bake_canopy_occlusion(surfels: &mut [SourceSurfel], first_leaf: usize) {
    if first_leaf == surfels.len() {
        return;
    }
    let (mut low, mut high) = (surfels[0].position, surfels[0].position);
    for surfel in surfels.iter() {
        low = low.min(surfel.position);
        high = high.max(surfel.position);
    }
    let size = high - low;
    let cell = (size.x.max(size.y).max(size.z) / 48.0).max(0.02);
    let dims = [size.x, size.y, size.z].map(|s| (s / cell) as usize + 1);
    let locate = |p: Vec3| {
        let q = (p - low) / cell;
        (q.x >= 0.0 && q.y >= 0.0 && q.z >= 0.0)
            .then(|| [q.x as usize, q.y as usize, q.z as usize])
            .filter(|i| i[0] < dims[0] && i[1] < dims[1] && i[2] < dims[2])
            .map(|i| i[0] + dims[0] * (i[1] + dims[1] * i[2]))
    };
    let mut density = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    for surfel in &surfels[first_leaf..] {
        if let Some(index) = locate(surfel.position) {
            density[index] += surfel.area() / (cell * cell);
        }
    }
    let directions = [
        (Vec3::new(0.0, 1.0, 0.0), 0.34),
        (Vec3::new(0.8, 0.6, 0.0), 0.165),
        (Vec3::new(-0.8, 0.6, 0.0), 0.165),
        (Vec3::new(0.0, 0.6, 0.8), 0.165),
        (Vec3::new(0.0, 0.6, -0.8), 0.165),
    ];
    for surfel in surfels.iter_mut() {
        let mut visible = 0.0;
        for (direction, weight) in directions {
            let mut depth = 0.0;
            for step in 1..=9 {
                let Some(index) = locate(surfel.position + direction * (cell * step as f32)) else {
                    break;
                };
                depth += density[index];
            }
            visible += weight * (-0.38 * depth).exp();
        }
        surfel.ao *= 0.12 + 0.88 * visible;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::parallel_map;

    #[test]
    fn every_species_grows_a_plausible_deterministic_tree() {
        parallel_map(&Species::ALL, |&species| {
            let tree = Skeleton::grow(species, 3);
            let again = Skeleton::grow(species, 3);
            assert_eq!(tree.joints.len(), again.joints.len());
            assert_eq!(tree.joints.last().unwrap().position, again.joints.last().unwrap().position);
            let height = tree.height();
            assert!((0.6..30.0).contains(&height), "{} height {height}", species.name());
            assert!(tree.joints.iter().enumerate().skip(1).all(|(i, j)| (j.parent as usize) < i));
            let surfels = tree.skin();
            assert!(surfels.len() > 5_000, "{} only {}", species.name(), surfels.len());
            assert!(surfels.len() < 1_500_000, "{} {}", species.name(), surfels.len());
            assert!(surfels.iter().all(|s| (s.normal.length() - 1.0).abs() < 1.0e-3));
            assert!(surfels.iter().all(|s| s.tangent.dot(s.normal).abs() < 0.8));
        });
    }

    #[test]
    fn limbs_never_thicken_towards_the_tips() {
        let tree = Skeleton::grow(Species::Oak, 9);
        for joint in tree.joints.iter().skip(1) {
            assert!(joint.radius <= tree.joints[joint.parent as usize].radius + 1.0e-6);
        }
        assert!((0.08..0.9).contains(&tree.joints[0].radius), "trunk {}", tree.joints[0].radius);
    }

    #[test]
    fn a_tree_grows_monotonically_with_age() {
        let tree = Skeleton::grow(Species::Oak, 4);
        let mut previous = (0, 0.0, 0.0);
        for step in 1..=8 {
            let young = tree.at_age(step as f32 / 8.0);
            let now = (young.joints.len(), young.height(), young.joints[0].radius);
            assert!(now.0 >= previous.0 && now.1 >= previous.1 && now.2 >= previous.2);
            previous = now;
        }
        assert_eq!(previous.0, tree.joints.len());
        // A sapling is mostly leaves, and shoots keep their identity.
        let sapling = tree.at_age(0.2);
        assert!(sapling.joints.iter().filter(|joint| joint.twig).count() > 100);
        let older: std::collections::HashSet<u32> = tree.at_age(0.21).joints.iter().map(|joint| joint.key).collect();
        let kept = sapling.joints.iter().filter(|joint| older.contains(&joint.key)).count();
        assert!(kept * 10 > sapling.joints.len() * 8, "{kept} of {}", sapling.joints.len());
    }
}
