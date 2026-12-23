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
/// The widest a shoot leaves its parent.
const FORK: f32 = 1.25;
/// No wood points further than this from any wood between it and the root.
const STRAY: f32 = 1.9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Species {
    Oak,
    Birch,
    Spruce,
    Willow,
    Cherry,
    Snag,
    Bush,
    /// Bare red trunk under a few flat clouds of needles.
    Pine,
    /// Small, many-stemmed, layered and scarlet.
    Maple,
    /// A dark green column.
    Cypress,
    /// Tall and smooth-barked; every other one is a copper beech.
    Beech,
    /// An oak some centuries on: squat, hollow, hung with ivy.
    Ancient,
}

impl Species {
    pub const ALL: [Self; 12] = [
        Self::Oak, Self::Birch, Self::Spruce, Self::Willow, Self::Cherry, Self::Snag, Self::Bush,
        Self::Pine, Self::Maple, Self::Cypress, Self::Beech, Self::Ancient,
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
            Self::Pine => "pine",
            Self::Maple => "maple",
            Self::Cypress => "cypress",
            Self::Beech => "beech",
            Self::Ancient => "ancient",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|species| species.name() == name)
    }

    /// Drops its leaves and joins in the autumn colours.
    pub fn is_deciduous(self) -> bool {
        matches!(
            self,
            Self::Oak | Self::Birch | Self::Willow | Self::Cherry | Self::Bush | Self::Maple | Self::Beech | Self::Ancient
        )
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
            leaves_per_meter: 50.0,
            leaf: Foliage::Leaf { size: 0.078, aspect: 0.55, color: [0.075, 0.15, 0.028] },
            bark: [0.13, 0.095, 0.065],
            bark_depth: 0.10,
            stems: 1,
            tiers: 0,
            crook: 0.32,
            lean: 0.14,
            girth: 1.25,
            roots: 6,
            burls: 2,
            stubs: 2,
            dead: 0.07,
            hollow: 0.3,
            ivy: 0.35,
            fungi: 0,
            moss: 0.8,
            supple: 1.0,
            sag: 0.07,
            lift: 0.1,
            gnarl: 0.55,
        };
        match self {
            Self::Oak => oak,
            Self::Birch => Style {
                gnarl: 0.18,
                supple: 0.7,
                sag: 0.02,
                lift: 0.02,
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
                stems: 2,
                crook: 0.2,
                lean: 0.2,
                girth: 1.0,
                roots: 3,
                burls: 0,
                stubs: 1,
                hollow: 0.0,
                ivy: 0.0,
                moss: 0.15,
                pipe_exponent: 2.35,
                ..oak
            },
            Self::Willow => Style {
                gnarl: 0.28,
                supple: 1.1,
                sag: -0.08,
                lift: -0.14,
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
                stems: 2,
                lean: 0.3,
                crook: 0.45,
                girth: 1.5,
                roots: 8,
                ivy: 0.1,
                ..oak
            },
            Self::Cherry => Style {
                gnarl: 0.55,
                supple: 1.3,
                sag: 0.04,
                lift: 0.08,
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
                stems: 2,
                crook: 0.6,
                lean: 0.25,
                girth: 1.35,
                roots: 5,
                hollow: 0.2,
                ivy: 0.0,
                ..oak
            },
            Self::Snag => Style {
                gnarl: 0.28,
                supple: 1.2,
                sag: 0.04,
                lift: 0.06,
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
                crook: 0.3,
                lean: 0.25,
                girth: 1.4,
                stubs: 5,
                hollow: 1.0,
                ivy: 0.4,
                fungi: 9,
                ..oak
            },
            Self::Bush => Style {
                gnarl: 0.25,
                supple: 0.9,
                sag: 0.0,
                lift: 0.03,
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
                stems: 4,
                girth: 1.0,
                roots: 0,
                burls: 0,
                stubs: 0,
                hollow: 0.0,
                ivy: 0.0,
                moss: 0.0,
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
                burls: 0,
                hollow: 0.0,
                ivy: 0.0,
                fungi: 2,
                moss: 0.4,
                ..oak
            },
            Self::Pine => Style {
                gnarl: 0.60,
                supple: 1.3,
                sag: 0.05,
                lift: 0.14,
                height: 16.0,
                crown_base: 0.56,
                crown_radius: 3.9,
                crown_power: [0.25, 0.45],
                attractors: 900,
                influence: 4.0,
                kill: 0.62,
                tropism: 0.02,
                wander: 0.32,
                tip_radius: 0.0075,
                twig_length: 0.36,
                twig_gravity: -0.12,
                twigs_per_node: 4,
                leaves_per_meter: 58.0,
                leaf: Foliage::Needle { size: 0.074, color: [0.04, 0.11, 0.052] },
                bark: [0.17, 0.12, 0.09],
                bark_depth: 0.1,
                tiers: 4,
                crook: 0.55,
                lean: 0.3,
                girth: 1.1,
                roots: 7,
                burls: 0,
                stubs: 6,
                dead: 0.16,
                hollow: 0.0,
                ivy: 0.0,
                moss: 0.2,
                ..oak
            },
            Self::Maple => Style {
                gnarl: 0.45,
                supple: 1.2,
                sag: 0.03,
                lift: 0.03,
                height: 5.4,
                crown_base: 0.2,
                crown_radius: 3.5,
                crown_power: [0.35, 0.45],
                attractors: 1500,
                influence: 2.6,
                kill: 0.4,
                step: 0.17,
                tropism: -0.02,
                wander: 0.3,
                tip_radius: 0.0045,
                twig_length: 0.34,
                twig_gravity: 0.16,
                leaves_per_meter: 74.0,
                leaf: Foliage::Leaf { size: 0.041, aspect: 0.9, color: [0.4, 0.032, 0.02] },
                bark: [0.2, 0.17, 0.14],
                bark_depth: 0.02,
                stems: 3,
                tiers: 5,
                crook: 0.7,
                lean: 0.3,
                girth: 1.2,
                roots: 5,
                burls: 0,
                stubs: 0,
                hollow: 0.0,
                ivy: 0.0,
                ..oak
            },
            Self::Cypress => Style {
                gnarl: 0.00,
                supple: 0.8,
                sag: 0.0,
                lift: 0.0,
                height: 12.5,
                crown_base: 0.035,
                crown_radius: 1.05,
                crown_power: [0.3, 0.6],
                attractors: 2300,
                influence: 1.6,
                kill: 0.33,
                step: 0.2,
                tropism: 0.7,
                wander: 0.1,
                tip_radius: 0.004,
                twig_length: 0.3,
                twig_gravity: -0.3,
                twigs_per_node: 6,
                leaves_per_meter: 80.0,
                leaf: Foliage::Needle { size: 0.066, color: [0.02, 0.055, 0.028] },
                bark: [0.19, 0.13, 0.1],
                bark_depth: 0.06,
                crook: 0.05,
                lean: 0.03,
                girth: 1.0,
                roots: 4,
                burls: 0,
                stubs: 0,
                dead: 0.0,
                hollow: 0.0,
                ivy: 0.0,
                moss: 0.0,
                ..oak
            },
            Self::Beech => Style {
                gnarl: 0.22,
                supple: 0.65,
                sag: 0.02,
                lift: 0.1,
                height: 17.5,
                crown_base: 0.26,
                crown_radius: 5.2,
                crown_power: [0.4, 0.75],
                attractors: 1900,
                kill: 0.95,
                tropism: 0.26,
                wander: 0.12,
                twig_length: 0.7,
                twig_gravity: 0.2,
                leaves_per_meter: 46.0,
                leaf: Foliage::Leaf { size: 0.068, aspect: 0.66, color: [0.1, 0.19, 0.03] },
                bark: [0.3, 0.3, 0.28],
                bark_depth: 0.012,
                stems: 1,
                crook: 0.12,
                lean: 0.08,
                girth: 1.3,
                roots: 9,
                burls: 1,
                stubs: 1,
                hollow: 0.0,
                ivy: 0.55,
                moss: 0.5,
                ..oak
            },
            Self::Ancient => Style {
                gnarl: 0.95,
                supple: 1.9,
                sag: 0.17,
                lift: 0.2,
                height: 10.5,
                crown_base: 0.24,
                crown_radius: 8.2,
                crown_power: [0.45, 0.5],
                attractors: 2100,
                kill: 0.9,
                tropism: 0.0,
                wander: 0.42,
                twigs_per_node: 3,
                leaves_per_meter: 46.0,
                bark: [0.15, 0.115, 0.085],
                bark_depth: 0.13,
                crook: 0.5,
                lean: 0.2,
                girth: 2.5,
                roots: 11,
                burls: 9,
                stubs: 5,
                dead: 0.3,
                hollow: 1.0,
                ivy: 0.7,
                fungi: 7,
                moss: 1.0,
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
    /// Most trunks a single root may send up.
    stems: usize,
    /// Flat storeys the foliage gathers in; 0 fills the whole crown.
    tiers: usize,
    /// How far the trunk wanders and leans on its way up.
    crook: f32,
    lean: f32,
    /// Extra thickness of old wood at the foot.
    girth: f32,
    roots: usize,
    burls: usize,
    /// Broken-off limbs along the trunk, and the share of dead branches.
    stubs: usize,
    dead: f32,
    /// Chance of a hollow in the trunk.
    hollow: f32,
    /// Fraction of the height ivy may climb to.
    ivy: f32,
    fungi: usize,
    moss: f32,
    /// How readily the wood bends: 1 is an oak, more is gnarled.
    supple: f32,
    /// How far a limb bows down amidships, and how far its end turns up.
    sag: f32,
    lift: f32,
    /// How sharp an elbow a limb may take where it forks, in radians.
    gnarl: f32,
}

/// What happened to one particular tree: no two of a species share it.
#[derive(Clone, Debug, Default)]
struct History {
    lean: Vec3,
    /// Phases of the trunk's wander and of the crown's uneven outline.
    phase: [f32; 4],
    stems: usize,
    /// Storm damage: sectors of the crown that are missing (azimuth, half
    /// width, from, to as crown fractions).
    wounds: Vec<[f32; 4]>,
    /// Height, azimuth, half width and half height.
    hollow: Option<[f32; 4]>,
    /// Height, azimuth, size.
    burls: Vec<[f32; 3]>,
    ivy: f32,
}

impl History {
    fn new(style: &Style, rng: &mut Rng) -> Self {
        use std::f32::consts::TAU;
        let base = style.height * style.crown_base;
        let heading = rng.unit() * TAU;
        let lean = style.lean * rng.unit().powf(0.7);
        Self {
            lean: Vec3::new(heading.cos(), 0.0, heading.sin()) * lean,
            phase: std::array::from_fn(|_| rng.unit() * TAU),
            stems: 1 + rng.index(style.stems),
            wounds: (0..rng.index(3))
                .map(|_| {
                    let from = rng.range(0.0, 0.6);
                    [rng.unit() * TAU, rng.range(0.35, 0.8), from, from + rng.range(0.25, 0.5)]
                })
                .collect(),
            hollow: (rng.unit() < style.hollow).then(|| {
                [base * rng.range(0.25, 0.6), rng.unit() * TAU, rng.range(0.3, 0.55), rng.range(0.16, 0.42)]
            }),
            burls: (0..style.burls).map(|_| [base * rng.range(0.1, 1.1), rng.unit() * TAU, rng.range(0.1, 0.3)]).collect(),
            ivy: style.ivy * style.height * rng.unit(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub position: Vec3,
    /// Index of the parent joint; the root points at itself.
    pub parent: u32,
    pub radius: f32,
    /// Carries foliage.
    pub twig: bool,
    /// Creeps along the ground.
    pub root: bool,
    /// Thickness it had before whatever broke it, or at least must have.
    burden: f32,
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
    history: History,
}

impl Skeleton {
    pub fn grow(species: Species, seed: u64) -> Self {
        let mut style = species.style();
        let mut rng = Rng::new(seed ^ ((species as u64) << 32));
        let scale = rng.range(0.85, 1.15);
        let history = History::new(&style, &mut rng);
        // Now and then a pine has stood its whole life in the wind.
        if species == Species::Pine && seed % 7 == 5 {
            (style.crook, style.gnarl, style.supple) = (style.crook * 2.0, style.gnarl * 1.5, style.supple * 1.8);
        }
        // Proportions and leaf colour run in families, but loosely.
        style.crown_radius *= rng.range(0.82, 1.18);
        if let Foliage::Leaf { color, .. } = &mut style.leaf {
            if species == Species::Beech && seed % 2 == 1 {
                *color = [0.11, 0.026, 0.03];
            }
            let warm = rng.range(0.8, 1.25);
            *color = [color[0] * warm, color[1], color[2] / warm];
        }
        let mut skeleton = Self { joints: Vec::new(), style, species, seed, history };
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
            let sibling = self.joints[parent + 1..].iter().rev().take(64).filter(|j| j.twig && j.parent == parent as u32).count();
            hash3(self.joints[parent].key as i32, sibling as i32, 1, self.seed as u32)
        } else {
            self.joints.len() as u32
        };
        self.joints.push(Joint { position, parent: parent as u32, radius: 0.0, twig, key, root: false, burden: 0.0 });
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
        let history = self.history.clone();
        let shift: Vec<Vec3> = (0..style.tiers.max(1))
            .map(|_| Vec3::new(rng.signed(), 0.0, rng.signed()) * (style.crown_radius * 0.3))
            .collect();
        let mut attractors: Vec<Vec3> = Vec::with_capacity(style.attractors);
        while attractors.len() < style.attractors {
            let mut t = rng.unit();
            let mut aside = Vec3::ZERO;
            if style.tiers > 0 {
                let tier = (t * style.tiers as f32) as usize;
                t = ((tier as f32 + 0.5 + 0.2 * rng.signed()) / style.tiers as f32).clamp(0.01, 0.99);
                aside = shift[tier.min(style.tiers - 1)];
            }
            let [a, b] = style.crown_power;
            let radius = style.crown_radius * t.powf(a) * (1.0 - t).powf(b) / peak;
            // Bias towards the crown surface, where the light is.
            let ring = radius * rng.unit().powf(0.42);
            let angle = rng.unit() * std::f32::consts::TAU;
            let torn = history.wounds.iter().any(|&[at, half, low, high]| {
                (low..high).contains(&t) && wrapped(angle - at).abs() < half && ring > 0.3 * radius
            });
            if torn {
                continue;
            }
            let uneven = 1.0 + 0.22 * (angle * 2.0 + history.phase[2]).sin() + 0.14 * (angle * 3.0 + history.phase[3]).sin();
            let ring = ring * if style.tropism < 0.6 { uneven } else { 1.0 };
            let y = base + t * (style.height - base);
            let p = Vec3::new(ring * angle.cos(), y, ring * angle.sin()) + aside + history.lean * y;
            // Noise carves the envelope into separate leaf masses.
            if value3(p * (2.4 / style.crown_radius) + Vec3::new(self.seed as f32 % 97.0, 0.0, 0.0), 0, 11) > -0.28 {
                attractors.push(p);
            }
        }

        // Trunks climb to the crown base: they set out leaning, correct towards
        // the light, and each took one decisive turn when something befell it.
        let mut trunk = Vec::new();
        for stem in 0..history.stems {
            let around = history.phase[1] + stem as f32 / history.stems as f32 * std::f32::consts::TAU;
            let apart = if history.stems > 1 { 0.42 } else { 0.0 };
            let outward = Vec3::new(around.cos(), 0.0, around.sin()) * apart;
            let mut heading = (UP + outward * 1.6).normalized_or(UP);
            let turned = history.phase[0] + stem as f32 * 2.4;
            let fork = base * (0.3 + 0.45 * (history.phase[(stem + 2) % 4] / std::f32::consts::TAU));
            let kink = Vec3::new(turned.cos(), 0.0, turned.sin()) * (style.crook * 1.1);
            heading = (heading + history.lean).normalized_or(UP);
            let mut bent = false;
            let mut tip = 0;
            while self.joints[tip].position.y < base {
                if !bent && self.joints[tip].position.y > fork {
                    heading = (heading + kink).normalized_or(UP);
                    bent = true;
                }
                let wanted = (UP + history.lean * 0.7 + outward * 0.5).normalized_or(UP);
                let correction = (style.step * 4.0 / style.height).min(1.0);
                heading = (heading.lerp(wanted, correction) + rng.direction() * (style.wander * 0.04)).normalized_or(UP);
                tip = self.push(self.joints[tip].position + heading * style.step, tip, false);
                trunk.push(tip);
            }
        }
        self.spread_roots(rng);
        self.break_limbs(&trunk, rng);

        // (nearest joint, squared distance) per attractor, updated incrementally:
        // only joints born in the last round can improve it.
        let mut nearest = vec![(0usize, f32::INFINITY); attractors.len()];
        let mut fresh = 0;
        for _ in 0..400 {
            let born = self.joints.len();
            for (attractor, best) in attractors.iter().zip(&mut nearest) {
                for index in (fresh..born).filter(|&index| self.joints[index].burden == 0.0) {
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
        self.stiffen(&trunk);
    }

    /// Wood that has thickened does not wriggle. Each limb is drawn again as
    /// slow arcs that head for wherever it had wandered to: thick wood turns far
    /// less than thin, direction changes come mostly at forks, and no limb
    /// doubles back. Joints keep their parents and spacing.
    fn stiffen(&mut self, trunk: &[usize]) {
        self.assign_radii();
        let style = self.style;
        let count = self.joints.len();
        let grown: Vec<Vec3> = self.joints.iter().map(|joint| joint.position).collect();
        let mut fixed = vec![false; count];
        fixed[0] = true;
        for &joint in trunk {
            fixed[joint] = true;
        }
        let loose = |joint: &Joint| joint.root || joint.burden > 0.0;
        // The thickest child carries its limb on.
        let mut heir = vec![0usize; count];
        let mut children = vec![0u32; count];
        for index in 1..count {
            let parent = self.joints[index].parent as usize;
            if loose(&self.joints[index]) {
                continue;
            }
            children[parent] += 1;
            if heir[parent] == 0 || self.joints[heir[parent]].radius < self.joints[index].radius {
                heir[parent] = index;
            }
        }
        // Joints behind and ahead of each one along its limb, and where the
        // limb was making for when it set out.
        let mut ahead = vec![0u32; count];
        for index in (0..count).rev() {
            if heir[index] != 0 {
                ahead[index] = ahead[heir[index]] + 1;
            }
        }
        let mut behind = vec![0u32; count];
        let mut reach = vec![UP; count];
        for index in 1..count {
            let parent = self.joints[index].parent as usize;
            if heir[parent] == index && !fixed[parent] {
                behind[index] = behind[parent] + 1;
                reach[index] = reach[parent];
            } else {
                let mut end = index;
                while heir[end] != 0 {
                    end = heir[end];
                }
                reach[index] = (grown[end] - grown[parent]).normalized_or(UP);
            }
        }
        // Roots swell the very foot, so measure against the stoutest stem.
        let stoutest = (1..count)
            .filter(|&index| self.joints[index].parent == 0 && !loose(&self.joints[index]))
            .fold(self.style.tip_radius, |most, index| most.max(self.joints[index].radius));
        let scale = (13.0 / style.height).clamp(0.7, 4.0);
        let mut heading = vec![UP; count];
        // Metres of limb since it last took an elbow.
        let mut since = vec![0.0f32; count];
        for index in 1..count {
            let joint = self.joints[index];
            let parent = joint.parent as usize;
            let span = grown[index] - grown[parent];
            let own = span.normalized_or(UP);
            if fixed[index] || loose(&joint) {
                if !fixed[index] {
                    self.joints[index].position = grown[index] + (self.joints[parent].position - grown[parent]);
                }
                heading[index] = own;
                continue;
            }
            let thick = (joint.radius / stoutest).min(1.0);
            let look = ((0.5 + 3.0 * thick.sqrt()) / (scale * style.step * style.supple.sqrt())).round().max(1.0) as usize;
            let mut mark = index;
            for _ in 0..look {
                if heir[mark] == 0 {
                    break;
                }
                mark = heir[mark];
            }
            // Weight bows the limb amidships and the light turns its end up.
            let length = (behind[mark] + ahead[mark]) as f32 * style.step;
            let along = behind[mark] as f32 / (behind[mark] + ahead[mark]).max(1) as f32;
            let level = 1.0 - reach[index].y.abs();
            let bow = style.lift * along * along * along - style.sag * (std::f32::consts::PI * along).sin();
            let from = self.joints[parent].position;
            let mut goal = (grown[mark] + UP * (bow * level * length) - from).normalized_or(own);
            // Out to the light, never back into the trunk.
            let out = from - self.history.lean * from.y;
            let out = Vec3::new(out.x, 0.0, out.z);
            if out.length() > 0.5 {
                let out = out.normalized_or(UP);
                let inward = goal.dot(out).min(0.0);
                goal = (goal - out * (inward * 0.8)).normalized_or(own);
            }
            // Curvature in radians a metre falls as the wood thickens.
            let bend = (1.15 - 1.07 * thick.powf(0.25)) * style.supple * scale * style.step;
            // A limb keeps to its course; a side shoot chooses its own at the
            // fork it springs from.
            let carries_on = heir[parent] == index && parent != 0;
            let mut direction = if carries_on {
                let elbow = if children[parent] > 1 { 1.5 } else { 1.0 };
                turn(heading[parent], goal, bend * elbow)
            } else {
                turn(heading[parent], goal.lerp(own, 0.35).normalized_or(own), FORK)
            };
            // Here and there a fork leaves an elbow, where a leader was lost and
            // a side shoot took over. The limb then recovers slowly.
            since[index] = if carries_on { since[parent] + span.length() } else { 0.0 };
            if carries_on && children[parent] > 1 && since[index] * scale > 1.3 {
                let fate = |salt| hash3(index as i32, salt, 3, self.seed as u32) as f32 / u32::MAX as f32;
                if fate(1) < 0.55 {
                    let side = direction.any_perpendicular();
                    let other = direction.cross(side);
                    let around = fate(2) * std::f32::consts::TAU;
                    let aside = side * around.cos() + other * around.sin();
                    // The stouter the limb, the gentler the elbow.
                    let angle = style.gnarl * (0.5 + 0.5 * fate(3)) * (1.1 - thick).max(0.3);
                    direction = direction * angle.cos() + aside * angle.sin();
                    since[index] = 0.0;
                }
            }
            // Nothing curls back the way it came.
            let mut back = parent;
            while back != 0 {
                direction = turn(heading[back], direction, STRAY);
                back = self.joints[back].parent as usize;
            }
            heading[index] = direction;
            let mut position = from + heading[index] * span.length();
            position.y = position.y.max(0.05);
            self.joints[index].position = position;
        }
    }

    /// Roots that surface around the foot before they dive.
    fn spread_roots(&mut self, rng: &mut Rng) {
        let size = self.style.height / 13.0 * self.style.girth;
        for index in 0..self.style.roots {
            let mut heading = (index as f32 + 0.6 * rng.unit()) / self.style.roots as f32 * std::f32::consts::TAU;
            let thick = rng.range(0.045, 0.085) * size;
            let steps = 5 + rng.index(7);
            let mut tip = 0;
            for step in 0..steps {
                let s = (step + 1) as f32 / steps as f32;
                heading += rng.signed() * 0.45;
                let from = self.joints[tip].position;
                let y = thick * (1.3 * (1.0 - s) - 2.2 * s * s);
                let next = Vec3::new(from.x + heading.cos() * 0.24, y, from.z + heading.sin() * 0.24);
                tip = self.push(next, tip, false);
                let joint = &mut self.joints[tip];
                (joint.root, joint.burden) = (true, thick * (1.0 - 0.8 * s));
            }
        }
    }

    /// Limbs that snapped off long ago leave jagged stubs on the trunk.
    fn break_limbs(&mut self, trunk: &[usize], rng: &mut Rng) {
        let size = self.style.height / 13.0;
        for _ in 0..if trunk.len() < 6 { 0 } else { rng.index(self.style.stubs + 1) } {
            let from = trunk[trunk.len() / 3 + rng.index(trunk.len() - trunk.len() / 3)];
            let angle = rng.unit() * std::f32::consts::TAU;
            let mut heading = Vec3::new(angle.cos(), rng.range(-0.1, 0.6), angle.sin());
            let thick = rng.range(0.03, 0.075) * size;
            let mut tip = from;
            for step in 0..2 + rng.index(4) {
                heading = (heading + rng.direction() * 0.3).normalized_or(UP);
                tip = self.push(self.joints[tip].position + heading * (0.2 * size), tip, false);
                self.joints[tip].burden = thick * (1.0 - 0.08 * step as f32);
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
        // The longest child carries a branch on; the others fork off it.
        let mut heir = vec![0usize; woody];
        for index in 1..woody {
            let parent = self.joints[index].parent as usize;
            if heir[parent] == 0 || tip_distance[heir[parent]] < tip_distance[index] {
                heir[parent] = index;
            }
        }
        // Death is settled by birth order, which no later growth can change, so
        // a sapling's shoots do not vanish as it ages. No trunk dies whole.
        let mut eldest = vec![0usize; woody];
        for index in (1..woody).rev() {
            eldest[self.joints[index].parent as usize] = index;
        }
        let mut dead = vec![false; woody];
        let segments = (style.twig_length / 0.16).ceil().max(2.0) as usize;
        for index in 1..woody {
            let base = self.joints[index];
            // A side branch may have died; everything beyond it did too.
            let parent = base.parent as usize;
            let branches = parent != 0 && eldest[parent] != index;
            let fate = hash3(base.key as i32, 5, 2, self.seed as u32) as f32 / u32::MAX as f32;
            dead[index] = dead[parent] || branches && tip_distance[index] > 3 && fate < style.dead;
            if tip_distance[index] > 9 || base.burden > 0.0 || dead[index] {
                continue;
            }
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
                    heading = (heading + rng.direction() * 0.1 - UP * sag).normalized_or(UP);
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
            let drift = Vec3::new(rng.signed(), 0.0, rng.signed()) * (style.wander * 0.35) + self.history.lean * 0.3;
            tip = self.push(self.joints[tip].position + UP * style.step + drift * style.step, tip, false);
            trunk.push(tip);
        }
        self.spread_roots(rng);
        self.break_limbs(&trunk[..trunk.len() / 5], rng);
        let mut spin = 0.0f32;
        let wounds = self.history.wounds.clone();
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
                let torn = wounds.iter().any(|&[at, half, low, high]| {
                    (low..high).contains(&crown) && wrapped(spin - at).abs() < half
                });
                let length = (reach * rng.range(0.6, 1.12) + 0.18) * if torn { 0.35 } else { 1.0 };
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
            load[index] = load[index].max(self.style.tip_radius.max(self.joints[index].burden).powf(exponent));
            self.joints[index].radius = load[index].powf(1.0 / exponent);
            if index > 0 {
                let parent = self.joints[index].parent as usize;
                load[parent] += load[index];
            }
        }
        // Old wood keeps thickening long after the crown stops growing.
        let foot = self.joints[0].radius;
        for joint in self.joints.iter_mut().filter(|joint| !joint.root) {
            joint.radius *= 1.0 + (self.style.girth - 1.0) * (joint.radius / foot).min(1.0);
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
        self.grow_fungi(&mut rng, &mut surfels);
        let first_leaf = surfels.len();
        self.climb_ivy(&mut rng, &mut surfels);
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
                    let mut shade = 1.0;
                    if is_trunk {
                        let (relief, dark) = self.scars(center.y, radial, limb_radius);
                        spread += relief;
                        shade = dark;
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
                        color: self.bark_color(center, distance, angle, crevice, limb_radius, if is_trunk { 0.0 } else { radial.y }).map(|c| c * shade),
                        material: Material::Bark,
                        shape: Shape::Disc,
                        closed: true,
                        flex: self.flex(center, limb_radius, height),
                        ao: (1.0 - 0.65 * crevice) * shade.min(1.0).sqrt(),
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
                        if is_trunk && self.scars(center.y, radial, radius * 1.1).0 < -0.02 * radius {
                            continue;
                        }
                        surfels.push(SourceSurfel {
                            position: center + radial * core,
                            normal: radial,
                            tangent: axis,
                            radius: size,
                            aspect: (radius * 0.4 / size).clamp(0.05, 1.0),
                            color: self.bark_color(center, travelled, angle, 0.3, radius, 0.0),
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
        // A broken end shows splintered, weathered wood.
        let (end, radius) = limb[limb.len() - 1];
        if radius > 0.02 {
            let axis = (end - limb[limb.len() - 2].0).normalized_or(UP);
            let across = axis.any_perpendicular();
            let side = axis.cross(across);
            for _ in 0..((radius / 0.007).powi(2) * 3.0) as usize {
                let (r, angle) = (radius * rng.unit().sqrt(), rng.unit() * std::f32::consts::TAU);
                let at = across * (r * angle.cos()) + side * (r * angle.sin());
                let splinter = radius * (0.9 * value3(at * 60.0 + end, 0, 51).max(-0.4) - 0.3 * r / radius);
                let shade = rng.range(0.6, 1.1);
                surfels.push(SourceSurfel {
                    flex: self.flex(end, radius, height),
                    ..SourceSurfel::disc(
                        end + at + axis * splinter, (axis + rng.direction() * 0.5).normalized_or(axis), 0.011,
                        [0.34 * shade, 0.27 * shade, 0.19 * shade], Material::Bark,
                    )
                });
            }
        }
    }

    /// Hollows and burls: how far they move the trunk's surface, and how much
    /// light is left there.
    fn scars(&self, y: f32, radial: Vec3, radius: f32) -> (f32, f32) {
        let azimuth = radial.z.atan2(radial.x);
        let mut relief = 0.0;
        for &[height, at, size] in &self.history.burls {
            let d = ((y - height) / size).powi(2) + (wrapped(azimuth - at) * radius / size).powi(2);
            relief += size * 0.55 * (-2.2 * d).exp();
        }
        let mut light = 1.0;
        if let Some([height, at, wide, tall]) = self.history.hollow {
            let d = ((y - height) / tall).powi(2) + (wrapped(azimuth - at) / wide).powi(2);
            if d < 1.0 {
                relief -= radius * 0.62 * (1.0 - d).powf(0.35);
                light = 0.1 + 0.5 * d.powi(4);
            } else {
                // Bark rolls over the edge of the wound.
                relief += radius * 0.14 * smoothstep(1.9, 1.1, d);
            }
        }
        (relief, light)
    }

    /// Ivy: evergreen leaves that hug the wood on the side they started from.
    fn climb_ivy(&self, rng: &mut Rng, surfels: &mut Vec<SourceSurfel>) {
        let top = self.history.ivy;
        if top < 0.8 {
            return;
        }
        let height = self.height();
        for joint in self.joints.iter().skip(1).filter(|joint| !joint.twig && !joint.root && joint.radius > 0.05) {
            let start = self.joints[joint.parent as usize];
            let span = joint.position - start.position;
            let axis = span.normalized_or(UP);
            let across = axis.any_perpendicular();
            let side = axis.cross(across);
            let area = span.length() * joint.radius * std::f32::consts::TAU;
            for _ in 0..(area * 1500.0) as usize {
                let t = rng.unit();
                let center = start.position + span * t;
                let angle = rng.unit() * std::f32::consts::TAU;
                let radial = across * angle.cos() + side * angle.sin();
                let toward = (radial.z.atan2(radial.x) - self.history.phase[0]).cos();
                let cover = 0.5 * toward + 0.9 * value3(center * 1.7 + radial * 0.8, 0, 61) + 0.9 * (1.0 - center.y / top);
                if center.y > top || cover < 0.25 + 0.4 * rng.unit() {
                    continue;
                }
                let radius = start.radius + (joint.radius - start.radius) * t;
                let flare = 1.0 * (-center.y / (radius * 2.6)).exp();
                let shade = rng.range(0.55, 1.5);
                let normal = (radial + rng.direction() * 0.45 + UP * 0.25).normalized_or(radial);
                let down = -UP + rng.direction() * 0.6;
                surfels.push(SourceSurfel {
                    tangent: (down - normal * down.dot(normal)).normalized_or(axis),
                    aspect: 0.85,
                    shape: Shape::Leaf,
                    closed: false,
                    flex: self.flex(center, radius, height) + 0.02,
                    ..SourceSurfel::disc(
                        center + radial * (radius * (1.04 + flare) + 0.02 + 0.03 * rng.unit()), normal, rng.range(0.024, 0.044),
                        [0.03 * shade, 0.075 * shade, 0.022 * shade], Material::Needle,
                    )
                });
            }
        }
    }

    /// Shelf fungi on wood that is past caring.
    fn grow_fungi(&self, rng: &mut Rng, surfels: &mut Vec<SourceSurfel>) {
        let trunk: Vec<usize> = (1..self.joints.len().min(60))
            .filter(|&index| self.joints[index].parent as usize + 1 == index && !self.joints[index].root && self.joints[index].burden == 0.0)
            .filter(|&index| (0.25..3.2).contains(&self.joints[index].position.y))
            .collect();
        if trunk.is_empty() {
            return;
        }
        let home = rng.unit() * std::f32::consts::TAU;
        for _ in 0..self.style.fungi {
            let joint = self.joints[trunk[rng.index(trunk.len())]];
            let at = home + rng.signed() * 0.9;
            let out = Vec3::new(at.cos(), 0.0, at.sin());
            let side = Vec3::new(-at.sin(), 0.0, at.cos());
            let size = rng.range(0.06, 0.17);
            let root = joint.position + UP * (0.15 * rng.signed()) + out * (joint.radius * 0.96);
            for index in 0..420 {
                let r = ((index as f32 + 0.5) / 420.0).sqrt();
                let angle = index as f32 * 2.399_963;
                let (a, b) = (r * angle.cos(), r * angle.sin());
                let top = index % 2 == 0;
                let dome = 0.32 * size * (1.0 - r * r) * if top { 1.0 } else { -0.35 };
                let band = 0.75 + 0.25 * (r * 21.0).sin();
                let color = if !top || r > 0.93 { [0.62, 0.55, 0.42] } else { mix3([0.36, 0.17, 0.07], [0.55, 0.4, 0.22], r).map(|c| c * band) };
                surfels.push(SourceSurfel::disc(
                    root + side * (a * size) + out * (b * size * 0.9) + UP * dome,
                    (UP * if top { 1.0 } else { -1.0 } + (side * a + out * b) * (0.6 * r)).normalized_or(UP),
                    size * 0.075, color, Material::Bark,
                ));
            }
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

    fn bark_color(&self, center: Vec3, distance: f32, angle: f32, crevice: f32, radius: f32, up: f32) -> [f32; 3] {
        let mottle = 1.0 + 0.3 * fbm3(center * 5.0 + Vec3::new(angle.cos(), distance * 2.0, angle.sin()), 3, 41);
        let mut bark = self.style.bark;
        if self.species == Species::Pine {
            // Plates flake off higher up and bare the red bark.
            let bare = smoothstep(0.22, 0.42, center.y / self.style.height + 0.12 * mottle - 0.12);
            bark = mix3(bark, [0.43, 0.18, 0.065], bare);
        }
        let mut color = bark.map(|c| c * mottle * (1.0 - 0.6 * crevice));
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
            // It also carpets the tops of old limbs.
            let carpet = smoothstep(0.25, 0.8, up + 0.5 * fbm3(center * 3.0, 2, 93));
            let moss = moss.max(carpet) * self.style.moss.min(1.0);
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

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

/// The unit direction `from` turned towards `to` by at most `limit` radians.
fn turn(from: Vec3, to: Vec3, limit: f32) -> Vec3 {
    let cos = from.dot(to).clamp(-1.0, 1.0);
    if cos.acos() <= limit {
        return to;
    }
    let side = (to - from * cos).normalized_or(from.any_perpendicular());
    from * limit.cos() + side * limit.sin()
}

/// An angle brought into (-pi, pi].
fn wrapped(angle: f32) -> f32 {
    let turns = angle / std::f32::consts::TAU;
    (turns - turns.round()) * std::f32::consts::TAU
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
            .then_some([q.x as usize, q.y as usize, q.z as usize])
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
        let older = tree.at_age(0.21);
        let keys: std::collections::HashSet<u32> = older.joints.iter().map(|joint| joint.key).collect();
        // Inner wood sheds its shoots as the crown moves out; wood that still
        // bears leaves must bear the same ones.
        let host = |skeleton: &Skeleton, mut index: usize| {
            while skeleton.joints[index].twig {
                index = skeleton.joints[index].parent as usize;
            }
            index
        };
        let leafy: std::collections::HashSet<usize> =
            (0..older.joints.len()).filter(|&i| older.joints[i].twig).map(|i| host(&older, i)).collect();
        let shoots: Vec<usize> = (0..sapling.joints.len())
            .filter(|&i| sapling.joints[i].twig && leafy.contains(&host(&sapling, i)))
            .collect();
        let kept = shoots.iter().filter(|&&i| keys.contains(&sapling.joints[i].key)).count();
        assert!(shoots.len() > 100 && kept * 100 > shoots.len() * 98, "{kept} of {}", shoots.len());
    }

    /// Turning in radians a metre along thick and along thin wood, and the
    /// furthest any limb strays from the way it set out.
    fn turning(tree: &Skeleton) -> (f32, f32, f32) {
        let woody = |joint: &Joint| !joint.twig && !joint.root && joint.burden == 0.0;
        let joints = &tree.joints;
        let mut heir = vec![0usize; joints.len()];
        for index in 1..joints.len() {
            let parent = joints[index].parent as usize;
            if woody(&joints[index]) && (heir[parent] == 0 || joints[heir[parent]].radius < joints[index].radius) {
                heir[parent] = index;
            }
        }
        let segment = |index: usize| joints[index].position - joints[joints[index].parent as usize].position;
        let stoutest = (1..joints.len())
            .filter(|&index| joints[index].parent == 0 && woody(&joints[index]))
            .fold(0.0, |most: f32, index| most.max(joints[index].radius));
        let (mut thick, mut thin, mut strayed) = ((0.0, 0.0), (0.0, 0.0), 0.0f32);
        for start in 1..joints.len() {
            let parent = joints[start].parent as usize;
            if !woody(&joints[start]) || parent != 0 && heir[parent] == start {
                continue;
            }
            let first = segment(start).normalized_or(UP);
            let (mut before, mut index) = (first, heir[start]);
            while index != 0 {
                let span = segment(index);
                let now = span.normalized_or(UP);
                let angle = before.dot(now).clamp(-1.0, 1.0).acos();
                let bin = match joints[index].radius / stoutest {
                    r if r > 0.45 => Some(&mut thick),
                    r if r < 0.2 => Some(&mut thin),
                    _ => None,
                };
                if let Some(bin) = bin {
                    *bin = (bin.0 + angle, bin.1 + span.length());
                }
                strayed = strayed.max(first.dot(now).clamp(-1.0, 1.0).acos());
                (before, index) = (now, heir[index]);
            }
        }
        (thick.0 / thick.1.max(1.0e-3), thin.0 / thin.1.max(1.0e-3), strayed)
    }

    #[test]
    fn thick_wood_bends_slowly_and_no_limb_doubles_back() {
        parallel_map(&Species::ALL, |&species| {
            let (mut thick, mut thin) = (0.0, 0.0);
            for seed in 1..=4 {
                let (a, b, strayed) = turning(&Skeleton::grow(species, seed));
                println!("{} {seed}: thick {a:.3} thin {b:.3} strayed {strayed:.2}", species.name());
                (thick, thin) = (thick + a, thin + b);
                assert!(strayed < STRAY + 0.15, "{} {seed}: a limb turned {strayed} rad", species.name());
            }
            // A bush is all shoots, and has no thick wood to speak of.
            if species != Species::Bush {
                assert!(thick < thin, "{}: thick {thick} thin {thin}", species.name());
            }
        });
    }
}
