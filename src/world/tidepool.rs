//! Tide pools: basins carved into the shore, and the life in them.
//!
//! The basins are far narrower than a terrain texel, so they are not dug into
//! the height grid. Like the detail noise, they are a function applied on top of
//! it, here and in tidepool.wesl, so that feet and surfels agree.

use std::f32::consts::{PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::noise::{smoothstep, Rng};
use super::collide::Shape;
use super::scatter::{rotate, Instance};
use super::scenes::World;
use super::shore;
use super::terrain::{lattice_noise, Terrain};
use super::parallel_map;

/// Pools the shaders have room for.
pub const MAX_POOLS: usize = 8;
/// How far beyond its radius a pool still reshapes the ground.
const REACH: f32 = 4.6;
/// How much smaller the rock of a shelf is broken than that of the crags.
const ROCK: f32 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pool {
    pub x: f32,
    pub z: f32,
    /// The ground is above `level` everywhere on this circle.
    pub radius: f32,
    /// Height of the water left behind.
    pub level: f32,
}

impl Pool {
    pub fn depth(&self) -> f32 {
        (0.18 + 0.2 * self.radius).clamp(0.3, 0.8)
    }

    fn distance(&self, x: f32, z: f32) -> f32 {
        (x - self.x).hypot(z - self.z)
    }

    /// Which way the rock's beds run.
    fn strike(&self) -> (f32, f32) {
        let angle = 3.2 * lattice_noise(self.x * 0.37, self.z * 0.37, 219).0;
        (angle.cos(), angle.sin())
    }

    /// Ground height here, given what it was before; `shape` in tidepool.wesl.
    fn shape(&self, x: f32, z: f32, base: f32, relief: f32) -> f32 {
        let d = self.distance(x, z);
        if d >= self.radius + REACH {
            return base;
        }
        let noise = |scale: f32, salt: u32| lattice_noise(x * scale, z * scale, salt).0;
        let (cos, sin) = self.strike();
        let (dx, dz) = (x - self.x, z - self.z);
        // The coast's own broken, bedded rock, in miniature.
        let rock = self.level + 0.2 + relief.clamp(-0.35, 0.5);
        let wobble = 1.0 + 0.2 * noise(1.6, 211) + 0.1 * noise(4.0, 224);
        let lumps = noise(5.0, 225);
        let mut h = f32::MAX;
        // The main basin, and two small ones beside it.
        for (turn, out, size, depth) in [
            (0.0f32, 0.14f32, 0.66f32, self.depth()),
            (2.3, 0.68, 0.24, 0.22),
            (-2.0, 0.67, 0.2, 0.18),
        ] {
            let (s, c) = turn.sin_cos();
            let (ax, az) = (cos * c - sin * s, sin * c + cos * s);
            let t = (dx - ax * out * self.radius).hypot(dz - az * out * self.radius) / (size * self.radius * wobble);
            h = h.min(if t < 1.0 {
                let t2 = t * t;
                self.level - depth * (1.0 - t2 * t) + 0.03 * lumps * (1.0 - t2)
            } else {
                self.level + smoothstep(1.0, 1.25, t) * (rock - self.level)
            });
        }
        let q = d / self.radius;
        h = h.max(self.level + 0.12 + 0.05 * noise(3.1, 212).abs() - (1.0 - q).max(0.0) * self.radius * 1.1);
        let blend = smoothstep(self.radius + 1.1, self.radius + 4.0, d + 0.5 * noise(0.8, 213));
        h + (base - h) * blend
    }
}

/// A terrain sample `(height, dh/dx, dh/dz)` with the basins cut into it.
pub fn carved(pools: &[Pool], x: f32, z: f32, surface: (f32, f32, f32)) -> (f32, f32, f32) {
    let Some(pool) = pools.iter().find(|pool| pool.distance(x, z) < pool.radius + REACH) else {
        return surface;
    };
    let (h, gx, gz) = surface;
    let e = 0.02;
    let rock = shore::crag_relief(x * ROCK, z * ROCK, (0.0, 0.0, 0.0), 0.0, 0.0);
    let (r, rx, rz) = (rock.0 / ROCK, rock.1, rock.2);
    let here = pool.shape(x, z, h, r);
    let east = pool.shape(x + e, z, h + gx * e, r + rx * e);
    let south = pool.shape(x, z + e, h + gz * e, r + rz * e);
    (here, (east - here) / e, (south - here) / e)
}

/// The pools as the shaders read them.
pub fn uniform(pools: &[Pool]) -> [[f32; 4]; MAX_POOLS] {
    std::array::from_fn(|i| pools.get(i).map_or([0.0; 4], |p| [p.x, p.z, p.radius, p.level]))
}

/// Picks shore sites, the nearest to `start` first, and carves them.
pub fn dig(terrain: &mut Terrain, seed: u64, start: Vec3) {
    terrain.pools = sites(terrain, seed, start);
    let (texel, half, n) = (terrain.texel(), terrain.size * 0.5, terrain.resolution);
    for pool in terrain.pools.clone() {
        // Widen the culling bounds, at every level, around what was moved.
        let reach = pool.radius + REACH;
        let cell = |v: f32| (((v + half) / texel) as usize).min(n - 1);
        for z in cell(pool.z - reach)..=cell(pool.z + reach) {
            for x in cell(pool.x - reach)..=cell(pool.x + reach) {
                for (mip, &offset) in terrain.bound_levels.iter().enumerate() {
                    let range = &mut terrain.bounds[offset as usize + (z >> mip) * (n >> mip) + (x >> mip)];
                    range[0] = range[0].min(pool.level - pool.depth() - 0.1);
                    range[1] = range[1].max(pool.level + 0.8);
                }
            }
        }
        terrain.mow(pool.x, pool.z, pool.radius + 3.0);
    }
}

fn sites(terrain: &Terrain, seed: u64, start: Vec3) -> Vec<Pool> {
    const STEP: f32 = 4.0;
    let mut rng = Rng::new(seed ^ 0x71DE_B001);
    let count = (terrain.size * 0.9 / STEP) as i32;
    let ring = |x: f32, z: f32, radius: f32, step: i32| {
        let angle = step as f32 * TAU / 16.0;
        terrain.height(x + radius * angle.cos(), z + radius * angle.sin())
    };
    // Gentle ground close to the tide line, with the sea a few strides off.
    let mut candidates = Vec::new();
    for row in 0..count {
        for column in 0..count {
            let x = (column as f32 + rng.unit()) * STEP - terrain.size * 0.45;
            let z = (row as f32 + rng.unit()) * STEP - terrain.size * 0.45;
            let (h, gx, gz) = terrain.sample(x, z);
            if !(-0.2..0.8).contains(&h) || gx.hypot(gz) > 0.4 {
                continue;
            }
            if !(0..16).any(|step| ring(x, z, 14.0, step) < -0.6) {
                continue;
            }
            // Rock is where pools belong.
            let order = (x - start.x).hypot(z - start.z) + 25.0 * rng.unit() - 70.0 * terrain.zones(x, z, h)[2];
            candidates.push((order, x, z, h, gx.hypot(gz)));
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let wanted = 5 + rng.index(3);
    let mut pools: Vec<Pool> = Vec::new();
    for (_, x, z, h, slope) in candidates {
        if pools.len() == wanted {
            break;
        }
        // The first one found is the showpiece.
        let radius = if pools.is_empty() { 2.9 } else { rng.range(1.2, 2.8) };
        let level = (h + 0.05).clamp(0.26, 0.4);
        // The nearest may sit on a steeper bank, so that one is within reach.
        let first = pools.is_empty();
        if !first && slope > 0.22 {
            continue;
        }
        let range = if first { level - 2.2..level + 1.8 } else { level - 1.3..level + 0.7 };
        let apart = pools.iter().all(|p| p.distance(x, z) > 26.0);
        let level_ground = [radius * 0.6, radius + 1.0].iter().all(|&r| {
            (0..16).all(|step| range.contains(&ring(x, z, r, step)))
        });
        if apart && level_ground {
            pools.push(Pool { x, z, radius, level });
        }
    }
    pools
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Star,
    Anemone,
    Urchin,
    Mussels,
    Barnacles,
    Weed,
    Pebbles,
    Shells,
}

/// How a kind gathers in a pool of two metres radius.
struct Habit {
    /// Groups, and the fewest and most in each.
    groups: f32,
    members: (usize, usize),
    /// Radius of a group, and the room one member takes.
    spread: f32,
    room: f32,
    /// Distance from the middle as a share of the radius, and height
    /// relative to the water.
    near: f32,
    far: f32,
    low: f32,
    high: f32,
    /// Smallest and largest size; most are near the smallest.
    size: (f32, f32),
}

impl Kind {
    const ALL: [Self; 8] = [
        Self::Star, Self::Anemone, Self::Urchin, Self::Mussels,
        Self::Barnacles, Self::Weed, Self::Pebbles, Self::Shells,
    ];
    const VARIANTS: usize = 3;

    fn habit(self) -> Habit {
        let (groups, members, spread, room, near, far, low, high, size) = match self {
            Self::Star => (3.5, (1, 1), 0.0, 0.13, 0.0, 0.85, -0.9, -0.03, (0.8, 1.2)),
            Self::Anemone => (3.0, (3, 9), 0.24, 0.032, 0.0, 0.85, -0.6, -0.06, (0.6, 1.4)),
            Self::Urchin => (3.0, (2, 6), 0.18, 0.036, 0.0, 0.8, -0.9, -0.1, (0.75, 1.2)),
            Self::Mussels => (3.5, (7, 14), 0.22, 0.042, 0.4, 1.2, -0.12, 0.14, (0.75, 1.15)),
            Self::Barnacles => (7.0, (5, 14), 0.3, 0.055, 0.7, 1.5, 0.05, 0.45, (0.6, 1.5)),
            Self::Weed => (6.0, (4, 9), 0.25, 0.028, 0.2, 1.0, -0.14, 0.05, (0.55, 1.65)),
            Self::Pebbles => (16.0, (1, 4), 0.25, 0.08, 0.0, 2.3, -0.9, 0.6, (0.45, 1.5)),
            Self::Shells => (2.0, (1, 4), 0.2, 0.04, 0.0, 1.1, -0.9, 0.0, (0.5, 1.2)),
        };
        Habit { groups, members, spread, room, near, far, low, high, size }
    }

    /// Modelled large, then brought to life size.
    fn scale(self) -> f32 {
        match self {
            Self::Star => 0.4,
            Self::Anemone => 0.3,
            Self::Urchin => 0.31,
            Self::Mussels => 0.55,
            _ => 1.0,
        }
    }
}

/// Where one creature sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub kind: Kind,
    pub variant: usize,
    pub pool: usize,
    pub at: Vec3,
    pub up: Vec3,
    pub yaw: f32,
    pub scale: f32,
    /// Crusted on a boulder instead of the ground.
    pub on_rock: bool,
}

/// A dark block half sunk in or beside a pool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boulder {
    pub pool: usize,
    pub variant: usize,
    pub at: Vec3,
    pub yaw: f32,
    pub scale: f32,
}

const BOULDERS: usize = 3;

pub fn boulders(terrain: &Terrain, seed: u64) -> Vec<Boulder> {
    let mut placed = Vec::new();
    for (index, pool) in terrain.pools.iter().enumerate() {
        let mut rng = Rng::new(seed ^ 0xB0_1DE5 ^ (index as u64) << 32);
        let count = 7 + rng.index(6);
        let (cos, sin) = pool.strike();
        let mut angle = sin.atan2(cos) + 1.0;
        for n in 0..count {
            // Gathered in a few heaps rather than set round like a fence.
            angle += if n % 3 == 0 { rng.range(1.4, 2.6) } else { rng.range(-0.35, 0.35) };
            let inside = n % 5 == 4;
            let scale = if inside {
                rng.range(0.14, 0.34)
            } else if n % 3 == 0 {
                rng.range(0.6, 1.0)
            } else {
                rng.range(0.15, 0.42)
            };
            let d = if inside {
                pool.radius * rng.range(0.35, 0.7)
            } else if n % 3 == 0 {
                pool.radius + scale * 0.7 + rng.range(-0.1, 0.8)
            } else {
                pool.radius * rng.range(0.9, 1.0) + rng.range(0.0, 1.2)
            };
            let (x, z) = (pool.x + d * angle.cos(), pool.z + d * angle.sin());
            placed.push(Boulder {
                pool: index,
                variant: rng.index(BOULDERS),
                at: Vec3::new(x, terrain.surface(x, z).0 + 0.06 * scale, z),
                yaw: rng.unit() * TAU,
                scale,
            });
        }
    }
    placed
}

/// Gathers the life of every pool into its groups and crusts.
pub fn settle(terrain: &Terrain, seed: u64) -> Vec<Placement> {
    let rocks = boulders(terrain, seed);
    let shapes: Vec<Vec<SourceSurfel>> = (0..BOULDERS).map(boulder).collect();
    let mut placed = Vec::new();
    for (index, pool) in terrain.pools.iter().enumerate() {
        let mut rng = Rng::new(seed ^ 0x5EA5_7A12 ^ (index as u64) << 32);
        let mut taken: Vec<(f32, f32, f32)> = Vec::new();
        let share = (pool.radius / 2.0).powf(1.3);
        for kind in Kind::ALL {
            let habit = kind.habit();
            let ground = |x: f32, z: f32| {
                let (h, gx, gz) = terrain.surface(x, z);
                ((habit.low..habit.high).contains(&(h - pool.level))
                    && pool.distance(x, z) <= pool.radius * habit.far)
                    .then_some((h, gx, gz))
            };
            // What each kind looks for when it picks where to gather.
            let suits = |x: f32, z: f32, (h, gx, gz): (f32, f32, f32)| {
                let hollow = |step: f32| {
                    let around: f32 = [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)]
                        .iter()
                        .map(|(a, b)| terrain.surface(x + a, z + b).0)
                        .sum();
                    around * 0.25 > h + 0.004
                };
                match kind {
                    // Shaded walls and ledges.
                    Kind::Anemone => gx.hypot(gz) > 0.45,
                    Kind::Urchin => hollow(0.15),
                    // Cracks.
                    Kind::Mussels => hollow(0.07),
                    _ => true,
                }
            };
            let groups = if kind == Kind::Star {
                2 + rng.index(2)
            } else {
                (habit.groups * share).round().max(1.0) as usize
            };
            let mut found = 0;
            for attempt in 0..groups * 120 {
                if found == groups {
                    break;
                }
                let angle = rng.unit() * TAU;
                let far = habit.near * habit.near + (habit.far * habit.far - habit.near * habit.near) * rng.unit();
                let d = pool.radius * far.sqrt();
                let (cx, cz) = (pool.x + d * angle.cos(), pool.z + d * angle.sin());
                let Some(centre) = ground(cx, cz) else { continue };
                // Settle for less if the ideal spot never turns up.
                if attempt < groups * 80 && !suits(cx, cz, centre) {
                    continue;
                }
                found += 1;
                let members = habit.members.0 + rng.index(habit.members.1 - habit.members.0 + 1);
                let family = rng.index(Kind::VARIANTS);
                let mut count = 0;
                for _ in 0..members * 12 {
                    if count == members {
                        break;
                    }
                    let (a, r) = (rng.unit() * TAU, habit.spread * rng.unit());
                    let (x, z) = if count == 0 { (cx, cz) } else { (cx + r * a.cos(), cz + r * a.sin()) };
                    let Some((h, gx, gz)) = ground(x, z) else { continue };
                    let buried = rocks
                        .iter()
                        .any(|b| (x - b.at.x).hypot(z - b.at.z) < b.scale * 0.8);
                    if buried || taken.iter().any(|&(px, pz, r)| (x - px).hypot(z - pz) < r + habit.room) {
                        continue;
                    }
                    taken.push((x, z, habit.room));
                    let mut up = Vec3::new(-gx, 1.0, -gz).normalized_or(UP);
                    if kind == Kind::Weed {
                        // Fronds hang in towards the water.
                        let inward = Vec3::new(pool.x - x, 0.0, pool.z - z).normalized_or(UP);
                        up = (up + inward * 1.6).normalized_or(up);
                    }
                    let u = rng.unit();
                    placed.push(Placement {
                        kind,
                        // A group is mostly of one colour.
                        variant: if rng.unit() < 0.85 { family } else { rng.index(Kind::VARIANTS) },
                        pool: index,
                        at: Vec3::new(x, h, z),
                        up,
                        yaw: rng.unit() * TAU,
                        scale: habit.size.0 + (habit.size.1 - habit.size.0) * u * u,
                        on_rock: false,
                    });
                    count += 1;
                }
            }
        }
        // Barnacles crust the tops of the boulders above the water.
        for rock in rocks.iter().filter(|rock| rock.pool == index) {
            let shape = &shapes[rock.variant];
            let turn = Instance::new(rock.at, rock.yaw, rock.scale, 0, 0);
            let mut crusts: Vec<Vec3> = Vec::new();
            let wanted = (rock.scale * rock.scale * 40.0) as usize;
            for _ in 0..wanted * 8 {
                if crusts.len() >= wanted {
                    break;
                }
                // One side only: the other stays bare.
                let surfel = &shape[rng.index(shape.len())];
                if surfel.position.x < -0.2 || !(0.15..0.95).contains(&surfel.normal.y) {
                    continue;
                }
                let at = rock.at + rotate(turn.rotation, surfel.position) * rock.scale;
                if !(0.05..0.55).contains(&(at.y - pool.level)) || crusts.iter().any(|c| (*c - at).length() < 0.07) {
                    continue;
                }
                crusts.push(at);
                placed.push(Placement {
                    kind: Kind::Barnacles,
                    variant: rng.index(Kind::VARIANTS),
                    pool: index,
                    at,
                    up: rotate(turn.rotation, surfel.normal),
                    yaw: rng.unit() * TAU,
                    scale: rng.range(0.5, 1.1),
                    on_rock: true,
                });
            }
        }
    }
    placed
}

/// Moves shore rocks out of the pools, sets their own dark boulders, and
/// stocks them. Call before anything remembers instance numbers.
pub fn dress(world: &mut World, seed: u64) {
    if world.terrain.pools.is_empty() {
        return;
    }
    let pools = world.terrain.pools.clone();
    world.instances.retain(|instance| {
        let [x, y, z] = instance.position;
        // Nothing of the coast may stand or lean into a pool.
        let reach = world.colliders.reach(instance.root) * instance.scale;
        let spread = if y < 4.0 { reach + 1.0 } else { 0.0 };
        pools.iter().all(|pool| pool.distance(x, z) > pool.radius + spread.max(4.0))
    });
    let mut rng = Rng::new(seed ^ 0xB0A7);
    let shapes: Vec<(SurfelAsset, Shape)> = parallel_map(&[0, 1, 2], |&variant| {
        super::cache::keep(&format!("boulder-{variant}"), || {
            let surfels = boulder(variant);
            let shape = Shape::star(&surfels, Vec3::ZERO);
            (SurfelAsset::build("pool boulder", surfels), shape)
        })
    });
    let stones: Vec<u32> = shapes
        .into_iter()
        .map(|(asset, shape)| {
            let root = world.add_asset(&asset);
            world.colliders.set_shape(root, shape);
            root
        })
        .collect();
    for rock in boulders(&world.terrain, seed) {
        let seed = rng.next_u64() as u32;
        world.instances.push(Instance::new(rock.at, rock.yaw, rock.scale, stones[rock.variant], seed));
    }
    let jobs: Vec<(Kind, usize)> = Kind::ALL
        .iter()
        .flat_map(|&kind| (0..Kind::VARIANTS).map(move |variant| (kind, variant)))
        .collect();
    let assets = parallel_map(&jobs, |&(kind, variant)| {
        let name = format!("pool {kind:?} {variant}").to_lowercase();
        super::cache::keep(&name, || SurfelAsset::build(&name, creature(kind, variant)))
    });
    let roots: Vec<u32> = assets.iter().map(|asset| world.add_asset(asset)).collect();
    for placement in settle(&world.terrain, seed) {
        let kind = Kind::ALL.iter().position(|&k| k == placement.kind).unwrap_or(0);
        let root = roots[kind * Kind::VARIANTS + placement.variant];
        let instance = Instance::new(placement.at, placement.yaw, placement.scale, root, rng.next_u64() as u32);
        world.instances.push(instance.tilted(placement.up));
    }
    for (index, pool) in pools.iter().enumerate() {
        println!(
            "  tide pool {index} at={:.1},{:.2},{:.1} radius {:.1} level {:.2}",
            pool.x, pool.level, pool.z, pool.radius, pool.level
        );
    }
}

// ----------------------------------------------------------------- the life
// Everything is modelled with +y along the ground normal and the origin where
// it touches.

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

fn tint(color: [f32; 3], by: f32) -> [f32; 3] {
    color.map(|c| (c * by).clamp(0.0, 1.0))
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

/// Evenly spread directions.
fn spiral(count: usize) -> impl Iterator<Item = Vec3> {
    (0..count).map(move |index| {
        let y = 1.0 - (index as f32 + 0.5) * 2.0 / count as f32;
        let ring = (1.0 - y * y).max(0.0).sqrt();
        let angle = index as f32 * 2.399_963;
        Vec3::new(ring * angle.cos(), y, ring * angle.sin())
    })
}

/// An ellipsoid with semi-axes `half` along the frame `axes`. `paint` gets the
/// direction on the unit sphere; parts below the ground are left out.
fn blob(
    out: &mut Vec<SourceSurfel>,
    center: Vec3,
    axes: [Vec3; 3],
    half: [f32; 3],
    count: usize,
    paint: impl Fn(Vec3) -> [f32; 3],
) {
    // Knud Thomsen's approximation of an ellipsoid's area.
    let [a, b, c] = half.map(|h| h.powf(1.6));
    let area = 4.0 * PI * ((a * b + a * c + b * c) / 3.0).powf(1.0 / 1.6);
    let radius = (area / (count as f32 * PI)).sqrt() * 1.3;
    for d in spiral(count) {
        let position = center + axes[0] * (d.x * half[0]) + axes[1] * (d.y * half[1]) + axes[2] * (d.z * half[2]);
        if position.y < -0.02 {
            continue;
        }
        let normal = (axes[0] * (d.x / half[0]) + axes[1] * (d.y / half[1]) + axes[2] * (d.z / half[2])).normalized_or(UP);
        let mut surfel = SourceSurfel::disc(position, normal, radius, paint(d), Material::Solid);
        surfel.ao = 0.6 + 0.4 * smoothstep(-0.6, 0.6, normal.y);
        out.push(surfel);
    }
}

/// A round stalk along `path(t)`, `t` in 0..1; `look(t)` gives its radius,
/// colour and flex.
fn stalk(
    out: &mut Vec<SourceSurfel>,
    rings: usize,
    around: usize,
    path: impl Fn(f32) -> Vec3,
    look: impl Fn(f32) -> (f32, [f32; 3], f32),
) {
    for ring in 0..rings {
        let t = (ring as f32 + 0.5) / rings as f32;
        let along = path((t + 0.02).min(1.0)) - path((t - 0.02).max(0.0));
        let step = (path(1.0) - path(0.0)).length() / rings as f32;
        let along = along.normalized_or(UP);
        let side = along.any_perpendicular();
        let other = along.cross(side);
        let (radius, color, flex) = look(t);
        for k in 0..around {
            let angle = (k as f32 + 0.5 * (ring % 2) as f32) / around as f32 * TAU;
            let normal = side * angle.cos() + other * angle.sin();
            let size = (PI * radius / around as f32).max(step * 0.6) * 1.1;
            let mut surfel = SourceSurfel::disc(path(t) + normal * radius, normal, size, color, Material::Solid);
            surfel.flex = flex;
            surfel.closed = false;
            out.push(surfel);
        }
    }
}

fn creature(kind: Kind, variant: usize) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(0x71DE ^ (kind as u64) << 8 ^ variant as u64);
    let mut out = Vec::new();
    match kind {
        Kind::Star => star(&mut out, &mut rng, variant),
        Kind::Anemone => anemone(&mut out, &mut rng, variant),
        Kind::Urchin => urchin(&mut out, &mut rng, variant),
        Kind::Mussels => mussels(&mut out, &mut rng),
        Kind::Barnacles => barnacles(&mut out, &mut rng),
        Kind::Weed => weed(&mut out, &mut rng, variant),
        Kind::Pebbles => pebbles(&mut out, &mut rng),
        Kind::Shells => shells(&mut out, &mut rng, variant),
    }
    let size = kind.scale();
    for surfel in &mut out {
        surfel.position = surfel.position * size;
        surfel.radius *= size;
        surfel.flex *= size;
    }
    out
}

/// A block of dark, bedded rock, about a metre in radius.
fn boulder(variant: usize) -> Vec<SourceSurfel> {
    const SURFELS: usize = 14_000;
    let mut rng = Rng::new(0x5_1A7E + variant as u64);
    let bed = Vec3::new(rng.range(0.2, 0.55), 1.0, rng.signed() * 0.25).normalized_or(UP);
    let planes: Vec<(Vec3, f32)> = (0..11).map(|_| (rng.direction(), rng.range(0.5, 1.0))).collect();
    let squash = Vec3::new(rng.range(0.9, 1.35), rng.range(0.55, 0.8), rng.range(0.75, 1.1));
    let salt = 230 + variant as u32;
    let stratum = |p: Vec3| {
        let s = p.dot(bed) * 6.0 + 0.35 * lattice_noise(p.x * 2.0, p.z * 2.0, salt).0;
        (s - s.floor(), s.floor())
    };
    let point = |direction: Vec3| {
        // A sharp soft minimum keeps the broken faces and edges.
        let sum: f32 = planes.iter().map(|(n, d)| (-38.0 * d / direction.dot(*n).max(0.08)).exp()).sum();
        let radius = (-sum.ln() / 38.0).min(1.05);
        let (f, _) = stratum(direction * radius);
        let rough = lattice_noise(direction.x * 7.0 + direction.y * 3.0, direction.z * 7.0, salt + 1).0;
        let p = direction * (radius * (1.0 + 0.1 * (f - smoothstep(0.8, 1.0, f) - 0.4) + 0.035 * rough));
        Vec3::new(p.x * squash.x, p.y * squash.y, p.z * squash.z)
    };
    let step = 0.5 / (SURFELS as f32).sqrt();
    spiral(SURFELS)
        .map(|direction| {
            let side = direction.any_perpendicular();
            let other = direction.cross(side);
            let position = point(direction);
            let along = point((direction + side * step).normalized_or(direction)) - position;
            let across = point((direction + other * step).normalized_or(direction)) - position;
            let mut normal = along.cross(across).normalized_or(direction);
            if normal.dot(direction) < 0.0 {
                normal = -normal;
            }
            let (f, layer) = stratum(position);
            let tone = 0.5 + 0.5 * lattice_noise(layer * 0.73 + 0.31, 0.5, salt + 2).0;
            let grain = lattice_noise(position.x * 17.0 + position.y * 9.0, position.z * 17.0, salt + 3).0;
            let joint = lattice_noise(position.x * 2.3 + position.y * 0.6, position.z * 0.8, salt + 4).0.abs();
            let dark = if joint < 0.035 || f > 0.86 { 0.45 } else { 1.0 };
            let color = tint(blend([0.13, 0.12, 0.105], [0.3, 0.265, 0.21], tone), (1.0 + 0.45 * grain) * dark);
            let mut surfel = SourceSurfel::disc(position, normal, 0.026, color, Material::Rock);
            surfel.ao = 0.5 + 0.5 * smoothstep(-0.5, 0.35, position.y);
            surfel
        })
        .collect()
}

fn star(out: &mut Vec<SourceSurfel>, rng: &mut Rng, variant: usize) {
    let skin = [[0.3, 0.16, 0.04], [0.19, 0.062, 0.035], [0.26, 0.13, 0.045]][variant % 3];
    let knob = [[0.42, 0.29, 0.13], [0.3, 0.14, 0.085], [0.37, 0.25, 0.12]][variant % 3];
    let length = 0.2;
    for arm in 0..5 {
        let heading = arm as f32 / 5.0 * TAU + rng.signed() * 0.12;
        let curl = rng.signed() * 0.6;
        let reach = length * rng.range(0.85, 1.1);
        let spine = |t: f32| {
            let angle = heading + curl * t * t;
            Vec3::new(angle.cos(), 0.0, angle.sin()) * (reach * t)
        };
        let (rows, across) = (44, 17);
        for row in 0..rows {
            let t = (row as f32 + 0.5) / rows as f32;
            let width = 0.047 * (1.0 - t).powf(0.7) + 0.008;
            let along = (spine(t + 0.01) - spine(t - 0.01)).normalized_or(UP);
            let side = along.cross(UP).normalized_or(Vec3::new(1.0, 0.0, 0.0));
            for k in 0..across {
                let phi = (k as f32 + 0.5) / across as f32 * PI;
                // A ridge of pale knobs down the middle, more scattered beside it.
                let middle = k == across / 2 && row % 3 == 0;
                let spot = middle || rng.unit() < 0.055;
                let position = spine(t) + side * (phi.cos() * width)
                    + UP * (phi.sin() * width * 0.6 + 0.006 + if spot { 0.005 } else { 0.0 });
                let normal = (side * (phi.cos() * 0.6) + UP * phi.sin()).normalized_or(UP);
                let color = if spot { knob } else { tint(skin, rng.range(0.8, 1.15)) };
                let mut surfel = SourceSurfel::disc(position, normal, 0.0048, color, Material::Solid);
                surfel.ao = 0.55 + 0.45 * phi.sin();
                out.push(surfel);
            }
        }
    }
    blob(out, UP * 0.008, frame(0.0), [0.055, 0.032, 0.055], 500, |d| {
        if d.y > 0.93 { knob } else { skin }
    });
}

fn frame(yaw: f32) -> [Vec3; 3] {
    [Vec3::new(yaw.cos(), 0.0, yaw.sin()), UP, Vec3::new(-yaw.sin(), 0.0, yaw.cos())]
}

fn anemone(out: &mut Vec<SourceSurfel>, rng: &mut Rng, variant: usize) {
    let (body, arm, tip) = [
        ([0.03, 0.042, 0.018], [0.065, 0.088, 0.035], [0.12, 0.125, 0.065]),
        ([0.04, 0.028, 0.014], [0.085, 0.07, 0.032], [0.14, 0.115, 0.07]),
        ([0.03, 0.012, 0.01], [0.055, 0.022, 0.016], [0.075, 0.035, 0.025]),
    ][variant % 3];
    if variant % 3 == 2 {
        // Shut tight while the sea is away: a dark wet knob, gathered at the top.
        blob(out, UP * 0.012, frame(0.0), [0.06, 0.045, 0.06], 1400, |d| {
            let pucker = if d.y > 0.9 { 0.45 } else { 1.0 };
            let ridge = if (d.z.atan2(d.x) * 14.0).sin() > 0.6 { 1.35 } else { 1.0 };
            tint(blend(body, arm, d.y), pucker * ridge * (0.8 + 0.2 * tip[0]))
        });
        return;
    }
    let column = 0.052;
    let height = 0.06;
    stalk(out, 9, 36, |t| UP * (t * height), |t| (column * (1.15 - 0.3 * t * (1.0 - t) * 4.0), tint(body, 0.7 + 0.5 * t), 0.0));
    blob(out, UP * height, frame(0.0), [column * 1.1, 0.012, column * 1.1], 260, |d| {
        blend(tip, body, (d.x * d.x + d.z * d.z) * 1.5 - 0.1)
    });
    let count = 84;
    for index in 0..count {
        let share = (index as f32 + 0.5) / count as f32;
        let angle = index as f32 * 2.399_963;
        let out_dir = Vec3::new(angle.cos(), 0.0, angle.sin());
        let root = UP * height + out_dir * (column * (0.3 + 0.75 * share.sqrt()));
        let long = rng.range(0.055, 0.095) * (0.7 + 0.5 * share);
        // Inner tentacles stand up; outer ones droop outward.
        let lean = 0.25 + 1.2 * share + rng.signed() * 0.2;
        let first = UP * lean.cos() + out_dir * lean.sin();
        let bend = out_dir * (0.35 * share) + UP * (0.5 - share) + Vec3::new(rng.signed(), 0.0, rng.signed()) * 0.35;
        stalk(out, 11, 5, |t| root + first * (long * t) + bend * (long * 0.55 * t * t), |t| {
            let color = blend(arm, tip, smoothstep(0.6, 0.92, t));
            (0.0062 * (1.0 - 0.5 * t), color, 0.02 + 0.1 * t * t)
        });
    }
}

fn urchin(out: &mut Vec<SourceSurfel>, rng: &mut Rng, variant: usize) {
    let (shell, spine) = [
        ([0.012, 0.009, 0.013], [0.036, 0.025, 0.036]),
        ([0.015, 0.009, 0.01], [0.046, 0.025, 0.027]),
        ([0.008, 0.008, 0.008], [0.026, 0.022, 0.025]),
    ][variant % 3];
    let center = UP * 0.035;
    blob(out, center, frame(0.0), [0.058, 0.045, 0.058], 700, |d| {
        // Pale meridians between the rows of spines.
        let meridian = (d.z.atan2(d.x) * 5.0).sin().abs() < 0.2;
        if meridian { tint(spine, 1.15) } else { shell }
    });
    for d in spiral(300) {
        if d.y < -0.25 {
            continue;
        }
        let d = (d + Vec3::new(rng.signed(), rng.signed(), rng.signed()) * 0.1).normalized_or(d);
        let root = center + d * 0.048;
        let long = rng.range(0.04, 0.085);
        let shade = rng.range(0.8, 1.3);
        stalk(out, 6, 3, |t| root + d * (long * t), |t| {
            (0.0034 * (1.0 - 0.8 * t), tint(spine, shade * (0.6 + 0.9 * t)), 0.0)
        });
    }
}

fn mussels(out: &mut Vec<SourceSurfel>, rng: &mut Rng) {
    for index in 0..24 {
        let angle = index as f32 * 2.399_963;
        let d = 0.11 * (index as f32 / 24.0).sqrt();
        let center = Vec3::new(angle.cos() * d, rng.range(0.012, 0.03), angle.sin() * d);
        // Packed side by side, hinge down and tipped a little every way.
        let yaw = angle + rng.signed() * 0.7;
        let long = Vec3::new(yaw.cos() * 0.55, rng.range(0.5, 1.0), yaw.sin() * 0.55).normalized_or(UP);
        let wide = long.any_perpendicular();
        let thin = long.cross(wide);
        let size = rng.range(0.7, 1.2);
        let blue = rng.unit();
        blob(out, center, [wide, long, thin], [0.022 * size, 0.047 * size, 0.014 * size], 170, |d| {
            let base = blend([0.006, 0.008, 0.016], [0.02, 0.028, 0.05], blue);
            // Growth rings, and the worn tip.
            let ring = if ((d.y + d.x * d.x * 0.5) * 13.0).sin() > 0.75 { 2.2 } else { 1.0 };
            blend(tint(base, ring), [0.11, 0.1, 0.09], smoothstep(0.82, 0.98, d.y))
        });
    }
}

fn barnacles(out: &mut Vec<SourceSurfel>, rng: &mut Rng) {
    for index in 0..85 {
        let angle = index as f32 * 2.399_963;
        // A ragged patch, not a round one.
        let d = 0.085 * (index as f32 / 85.0).sqrt() * (1.0 + 0.45 * (angle * 0.21).sin()) + rng.signed() * 0.006;
        let base = Vec3::new(angle.cos() * d, 0.0, angle.sin() * d);
        let size = 0.0042 + 0.0062 * rng.unit().powi(2);
        let shade = tint([0.38, 0.375, 0.345], rng.range(0.6, 1.15));
        for ring in 0..3 {
            let t = ring as f32 / 2.0;
            for k in 0..10 {
                let a = k as f32 / 10.0 * TAU;
                let out_dir = Vec3::new(a.cos(), 0.0, a.sin());
                let position = base + out_dir * (size * (1.0 - 0.55 * t)) + UP * (size * 0.85 * t);
                let ridge = if k % 2 == 0 { 1.1 } else { 0.7 };
                let normal = (out_dir + UP * 0.6).normalized_or(UP);
                out.push(SourceSurfel::disc(position, normal, size * 0.34, tint(shade, ridge), Material::Rock));
            }
        }
        let mouth = base + UP * (size * 0.7);
        out.push(SourceSurfel::disc(mouth, UP, size * 0.42, [0.04, 0.03, 0.025], Material::Solid));
    }
}

fn weed(out: &mut Vec<SourceSurfel>, rng: &mut Rng, variant: usize) {
    // Olive straps, frilled green lettuce, and crimson tufts.
    let (color, blades, long, width) = [
        ([0.065, 0.048, 0.016], 13, 0.24, 0.012),
        ([0.04, 0.062, 0.024], 9, 0.13, 0.028),
        ([0.055, 0.042, 0.022], 24, 0.12, 0.006),
    ][variant % 3];
    for blade in 0..blades {
        let heading = blade as f32 * 2.399_963;
        let out_dir = Vec3::new(heading.cos(), 0.0, heading.sin());
        let side = out_dir.cross(UP).normalized_or(Vec3::new(1.0, 0.0, 0.0));
        let length = long * rng.range(0.6, 1.2);
        let lean = rng.range(0.15, 0.8);
        let phase = rng.unit() * TAU;
        let shade = rng.range(0.75, 1.3);
        let point = |t: f32| {
            out_dir * (0.012 + length * lean * t) + UP * (length * (t - 0.45 * lean * t * t))
                + side * (0.015 * (t * 6.0 + phase).sin() * t)
        };
        let (rows, across) = (22, 7);
        for row in 0..rows {
            let t = (row as f32 + 0.5) / rows as f32;
            let along = (point(t + 0.02) - point(t - 0.02)).normalized_or(UP);
            let normal = side.cross(along).normalized_or(UP);
            let half = width * (PI * (0.12 + 0.85 * t)).sin().max(0.15);
            for k in 0..across {
                let u = k as f32 / (across - 1) as f32 * 2.0 - 1.0;
                let frill = if variant % 3 == 1 { 0.009 * (t * 22.0 + u * 3.0 + phase).sin() * u.abs() } else { 0.0 };
                let position = point(t) + side * (u * half) + normal * frill;
                let rib = if k == across / 2 { 1.35 } else { 1.0 };
                let size = (half / across as f32 * 1.5).max(length / rows as f32 * 0.62);
                let mut surfel = SourceSurfel::disc(position, normal, size, tint(color, shade * rib * (0.7 + 0.4 * t)), Material::Solid);
                surfel.tangent = along;
                surfel.aspect = (half / across as f32 * 1.6 / size).clamp(0.2, 1.0);
                surfel.closed = false;
                surfel.flex = 0.16 * t * t;
                out.push(surfel);
            }
        }
    }
}

fn pebbles(out: &mut Vec<SourceSurfel>, rng: &mut Rng) {
    let stones = [[0.2, 0.17, 0.13], [0.07, 0.075, 0.09], [0.13, 0.1, 0.075], [0.24, 0.22, 0.19], [0.11, 0.11, 0.095]];
    for index in 0..11 {
        let angle = index as f32 * 2.399_963;
        let d = 0.14 * (index as f32 / 11.0).sqrt();
        let size = rng.range(0.014, 0.038);
        let center = Vec3::new(angle.cos() * d, size * 0.3, angle.sin() * d);
        let color = stones[rng.index(stones.len())];
        let fleck = rng.unit() * 40.0;
        let half = [size * rng.range(0.9, 1.5), size * rng.range(0.45, 0.7), size];
        blob(out, center, frame(rng.unit() * TAU), half, 190, |d| {
            tint(color, 1.0 + 0.3 * (d.x * 9.0 + fleck).sin() * (d.z * 11.0).sin() * (d.y * 7.0).cos())
        });
    }
}

fn shells(out: &mut Vec<SourceSurfel>, rng: &mut Rng, variant: usize) {
    let (pale, dark) = [
        ([0.24, 0.21, 0.17], [0.11, 0.085, 0.06]),
        ([0.19, 0.17, 0.16], [0.075, 0.06, 0.055]),
        ([0.17, 0.15, 0.11], [0.08, 0.07, 0.045]),
    ][variant % 3];
    // Fan shells lying dome up.
    for index in 0..4 {
        let angle = index as f32 * 2.4 + rng.signed();
        let hinge = Vec3::new(angle.cos(), 0.0, angle.sin()) * (0.03 + 0.025 * index as f32);
        let size = rng.range(0.03, 0.05);
        let [ahead, _, side] = frame(rng.unit() * TAU);
        for row in 0..18 {
            let r = (row as f32 + 0.5) / 18.0;
            for k in 0..28 {
                let fan = (k as f32 / 27.0 - 0.5) * 2.3;
                let rib = (fan * 14.0).cos();
                let lift = size * (0.32 * (PI * r * 0.85).sin() + 0.05 * rib * r) + 0.003;
                let position = hinge + (ahead * fan.cos() + side * fan.sin()) * (r * size) + UP * lift;
                let color = blend(pale, dark, smoothstep(0.2, 0.9, (r * 17.0).sin()) * 0.8 + if rib < -0.6 { 0.4 } else { 0.0 });
                let normal = (UP * 1.4 - ahead * (0.8 * (PI * r).cos())).normalized_or(UP);
                let mut surfel = SourceSurfel::disc(position, normal, size * 0.055, color, Material::Solid);
                surfel.closed = false;
                out.push(surfel);
            }
        }
    }
    // And a coiled snail shell or two.
    for index in 0..2 {
        let at = Vec3::new(rng.signed() * 0.09, 0.0, 0.05 + 0.05 * index as f32);
        let turn = rng.unit() * TAU;
        for whorl in 0..14 {
            let t = whorl as f32 / 13.0;
            let angle = turn + t * 2.4 * TAU;
            let coil = 0.022 * (1.0 - t);
            let size = 0.018 * (1.0 - 0.75 * t);
            let center = at + Vec3::new(angle.cos() * coil, size * 0.6 + 0.028 * t, angle.sin() * coil);
            let color = if whorl % 3 == 0 { dark } else { pale };
            blob(out, center, frame(0.0), [size, size * 0.8, size], 70, |_| color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn island() -> Terrain {
        let mut terrain = Terrain::generate(7, 1024, 2048.0);
        let glade = terrain.find_glade(7);
        dig(&mut terrain, 7, glade);
        terrain
    }

    #[test]
    fn pools_are_deterministic_and_lie_on_the_shore() {
        let terrain = island();
        assert!((4..=7).contains(&terrain.pools.len()), "{}", terrain.pools.len());
        assert_eq!(terrain.pools, island().pools);
        for pool in &terrain.pools {
            assert!((0.25..=0.6).contains(&pool.level));
            assert!((1.5..=5.0).contains(&(pool.radius * 1.6)), "width {}", pool.radius * 1.6);
            assert!((0.3..=0.8).contains(&pool.depth()));
            let sea_near = (0..64).any(|i| {
                let a = i as f32 / 64.0 * TAU;
                [8.0, 14.0, 20.0].iter().any(|r| terrain.height(pool.x + r * a.cos(), pool.z + r * a.sin()) < 0.0)
            });
            assert!(sea_near, "no sea near {pool:?}");
        }
    }

    #[test]
    fn every_basin_holds_water() {
        let terrain = island();
        for pool in &terrain.pools {
            for i in 0..256 {
                let a = i as f32 / 256.0 * TAU;
                for extra in [0.0, 0.2, 0.45] {
                    let r = pool.radius + extra;
                    let (h, ..) = terrain.surface(pool.x + r * a.cos(), pool.z + r * a.sin());
                    assert!(h > pool.level + 0.05, "rim of {pool:?} at {h}");
                }
            }
            let (floor, ..) = terrain.surface(pool.x, pool.z);
            assert!(floor < pool.level - 0.25, "{pool:?} floor {floor}");
        }
    }

    #[test]
    fn creatures_sit_on_the_ground_in_their_part_of_the_pool() {
        let terrain = island();
        let placed = settle(&terrain, 7);
        assert_eq!(placed, settle(&terrain, 7));
        for kind in Kind::ALL {
            assert!(placed.iter().any(|p| p.kind == kind), "no {kind:?}");
        }
        for p in placed.iter().filter(|p| !p.on_rock) {
            let pool = terrain.pools[p.pool];
            assert!((terrain.surface(p.at.x, p.at.z).0 - p.at.y).abs() < 1.0e-4);
            let habit = p.kind.habit();
            assert!(pool.distance(p.at.x, p.at.z) <= pool.radius * habit.far + 1.0e-3);
            assert!((habit.low..habit.high).contains(&(p.at.y - pool.level)));
        }
        for (index, _) in terrain.pools.iter().enumerate() {
            let stars = placed.iter().filter(|p| p.pool == index && p.kind == Kind::Star).count();
            assert!(stars <= 5, "{stars} sea stars");
            let rocks = boulders(&terrain, 7).iter().filter(|b| b.pool == index).count();
            assert!((6..=12).contains(&rocks));
        }
    }

    #[test]
    fn nothing_else_stands_in_a_pool() {
        use crate::world::scenes::Scene;
        let world = World::build(&Scene::Island, 7).unwrap();
        for instance in &world.instances {
            let name = world.assets.iter().find(|a| a.root == instance.root).map_or("", |a| a.name.as_str());
            if name.starts_with("pool ") {
                continue;
            }
            let [x, _, z] = instance.position;
            for pool in &world.terrain.pools {
                assert!(pool.distance(x, z) > pool.radius, "{name} in {pool:?}");
            }
        }
    }

    #[test]
    fn only_sea_stars_stand_out() {
        for kind in Kind::ALL.into_iter().filter(|&kind| kind != Kind::Star) {
            for variant in 0..Kind::VARIANTS {
                let surfels = creature(kind, variant);
                let loud = surfels.iter().filter(|s| {
                    let [r, g, b] = s.color;
                    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
                    high > 0.2 && high - low > 0.12
                });
                assert_eq!(loud.count(), 0, "{kind:?} {variant}");
            }
        }
    }

    #[test]
    fn creatures_are_modest_assets() {
        for kind in Kind::ALL {
            for variant in 0..Kind::VARIANTS {
                let surfels = creature(kind, variant);
                assert!((700..9_000).contains(&surfels.len()), "{kind:?} {variant}: {}", surfels.len());
                assert!(surfels.iter().all(|s| s.position.length() < 0.45 && s.position.y > -0.05 && s.radius < 0.05));
            }
        }
    }
}
