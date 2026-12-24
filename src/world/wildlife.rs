//! Animals of the island: seabirds, crabs and whatever else moves on its own.
//!
//! Each is a handful of rigid or bending surfel parts, like the character, and
//! nothing about them is special to the renderer. They think in fixed steps of
//! a sixtieth of a second and the pictures in between are blended, so the same
//! seed and time always give the same animals at any frame rate.
//!
//! Only the surroundings of the viewer are populated: a group left far behind
//! moves to the nearest fitting place that is out of sight. Animals keep out
//! of the player's way and never block it; the blade fells them. What they do
//! with their day follows from their needs, see `habits.rs`.
//! They face -z; wings and limbs hang along -y from the joint they turn around.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::camera::Camera;
use super::collide::{Blow, Colliders, Shape};
use super::habits::{Day, Food, Larder, Nature, Needs, Plate, Sighting};
use super::hero::{blend, capsule, compose, ellipsoid, from_frame, hang, mix, quaternion, reach, sculpt};
use super::noise::{fbm3, smoothstep, Rng};
use super::parallel_map;
use super::player::Player;
use super::renderer::Environment;
use super::scatter::{rotate, Instance};
use super::scenes::World;
use super::terrain::Terrain;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const RIGHT: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BACK: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const TICK: f32 = 1.0 / 60.0;
const GRAVITY: f32 = 9.8;

/// A felled animal lies still for this long, then turns into petals.
const REST: f32 = 6.0;
const DISSOLVE: f32 = 0.8;
/// Groups farther away than this look for a place closer to the viewer.
const RANGE: f32 = 230.0;
/// Small ones are not seen from as far, and keep closer.
const NEARBY: f32 = 90.0;

// ------------------------------------------------------------------- shared

/// Direction faced for a heading (as a camera yaw) and a pitch.
fn toward(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos())
}

fn yaw_of(v: Vec3) -> f32 {
    v.x.atan2(-v.z)
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// The signed angle that turns heading `from` into `to`.
fn turn_between(from: f32, to: f32) -> f32 {
    (to - from + PI).rem_euclid(TAU) - PI
}

/// How much of a difference is made up in one tick at `rate` per second.
fn ease(rate: f32) -> f32 {
    1.0 - (-rate * TICK).exp()
}

fn attitude(yaw: f32, pitch: f32, bank: f32) -> [f32; 4] {
    let forward = toward(yaw, pitch);
    let level = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    let above = level.cross(forward);
    let (sin, cos) = bank.sin_cos();
    from_frame(level * cos - above * sin, above * cos + level * sin, -forward)
}

/// Orientation of a wing that reaches along `span` with its top facing `top`.
fn spread_wing(span: Vec3, top: Vec3) -> [f32; 4] {
    let y = (-span).normalized_or(UP);
    let z = (top - y * top.dot(y)).normalized_or(y.any_perpendicular());
    from_frame(y.cross(z), y, z)
}

/// Where a body is and how it is turned; parts are placed relative to it.
#[derive(Clone, Copy)]
struct Frame {
    at: Vec3,
    turn: [f32; 4],
    scale: f32,
}

impl Frame {
    fn point(&self, local: Vec3) -> Vec3 {
        self.at + rotate(self.turn, local) * self.scale
    }

    fn part(&self, root: u32, joint: Vec3, turn: [f32; 4]) -> Instance {
        moving(root, self.point(joint), compose(self.turn, turn), self.scale)
    }
}

fn moving(root: u32, at: Vec3, rotation: [f32; 4], scale: f32) -> Instance {
    Instance { position: [at.x, at.y, at.z], scale, rotation, root, seed: 7, flags: Instance::MOVING, cuts: 0 }
}

/// Bends a part made as a cloth panel: metres per square metre towards x and z.
fn bent(part: Instance, x: f32, z: f32) -> Instance {
    let pack = |bend: f32| ((bend / 4.0).clamp(-1.0, 1.0) * 32767.0) as i32 as u32 & 0xffff;
    Instance { seed: pack(x) | pack(z) << 16, flags: part.flags | Instance::CLOTH, ..part }
}

fn halfway(a: &Instance, b: &Instance, t: f32) -> Instance {
    let place = |i: &Instance| Vec3::new(i.position[0], i.position[1], i.position[2]);
    let (from, to) = (place(a), place(b));
    let kind = Instance::HIDDEN | Instance::CLOTH;
    if a.root != b.root || (a.flags ^ b.flags) & kind != 0 || (to - from).length() > 3.0 {
        return *b;
    }
    let p = from.lerp(to, t);
    let same = if a.rotation.iter().zip(b.rotation).map(|(x, y)| x * y).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    let mixed: [f32; 4] = std::array::from_fn(|c| a.rotation[c] * same * (1.0 - t) + b.rotation[c] * t);
    let length = mixed.iter().map(|c| c * c).sum::<f32>().sqrt().max(1.0e-6);
    let bend = |shift: u32| {
        let value = |seed: u32| (seed >> shift) as u16 as i16 as f32;
        (value(a.seed) + (value(b.seed) - value(a.seed)) * t) as i32 as u32 & 0xffff
    };
    Instance {
        position: [p.x, p.y, p.z],
        scale: a.scale + (b.scale - a.scale) * t,
        rotation: mixed.map(|c| c / length),
        seed: if b.flags & Instance::CLOTH != 0 { bend(0) | bend(16) << 16 } else { b.seed },
        ..*b
    }
}

/// Whether an animal is up and about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Life {
    Well,
    /// Struck down this many seconds ago.
    Fallen(f32),
    /// A new one comes in this many seconds.
    Gone(f32),
    /// In somebody's beak, with this much of it left.
    Caught(f32),
}

impl Life {
    fn well(self) -> bool {
        self == Self::Well
    }

    /// 0 when well, rising to 1 as the body goes limp.
    fn limp(self) -> f32 {
        match self {
            Self::Fallen(t) => smoothstep(0.0, 0.5, t),
            Self::Caught(_) => 0.5,
            _ => 0.0,
        }
    }

    /// Size of the body: it shrinks away as it dissolves.
    fn size(self) -> f32 {
        match self {
            Self::Well => 1.0,
            Self::Fallen(t) => smoothstep(REST + DISSOLVE, REST, t),
            Self::Caught(left) => left,
            Self::Gone(_) => 0.0,
        }
    }

    /// Advances one tick. True at the moment the body starts to dissolve.
    fn pass(&mut self, rng: &mut Rng) -> bool {
        match self {
            Self::Well | Self::Caught(_) => false,
            Self::Fallen(t) => {
                let dissolving = *t < REST && *t + TICK >= REST;
                *t += TICK;
                if *t > REST + DISSOLVE {
                    *self = Self::Gone(rng.range(60.0, 120.0));
                }
                dissolving
            }
            Self::Gone(t) => {
                *t = (*t - TICK).max(0.0);
                false
            }
        }
    }
}

/// Whether a sphere is touched by the fan a blade sweeps.
fn cut_by(blow: &Blow, center: Vec3, radius: f32) -> bool {
    let to = center - blow.origin;
    let along = Vec3::new(to.dot(blow.forward), to.dot(blow.side), to.dot(blow.normal()));
    let distance = (along.x * along.x + along.y * along.y).sqrt();
    along.z.abs() < radius
        && distance < blow.reach + radius
        && distance > blow.start - radius
        && (distance < radius || along.y.atan2(along.x).abs() < blow.spread + radius / distance)
}

/// A limp body under gravity. Returns true once it lies still.
fn drop_dead(at: &mut Vec3, velocity: &mut Vec3, lift: f32, terrain: &Terrain) -> bool {
    velocity.y -= GRAVITY * TICK;
    *velocity = *velocity * (1.0 - 0.6 * TICK);
    *at = *at + *velocity * TICK;
    // Whatever falls into the sea floats.
    let floor = terrain.surface(at.x, at.z).0.max(-0.04) + lift;
    if at.y > floor {
        return false;
    }
    at.y = floor;
    *velocity = Vec3::new(velocity.x, 0.0, velocity.z) * 0.86;
    velocity.length() < 0.05
}

/// Whoever the animals are wary of.
#[derive(Clone, Copy, Debug)]
struct Walker {
    at: Vec3,
    speed: f32,
}

/// All an animal knows about the world in one tick.
struct Here<'a> {
    terrain: &'a Terrain,
    colliders: &'a Colliders,
    sites: &'a Sites,
    eye: Option<Camera>,
    walker: Option<Walker>,
    /// Something violent just happened: where, and how far it carries.
    alarms: &'a [(Vec3, f32)],
    day: Day,
    wind: Vec3,
    time: f32,
}

impl Here<'_> {
    /// The ground, or the sea where that is higher.
    fn surface(&self, p: Vec3) -> f32 {
        self.ground(p).max(self.day.sea)
    }

    /// Where danger comes from, for an animal that lets a calm walker come
    /// within `calm` metres. Runners worry them from farther away.
    fn danger(&self, p: Vec3, calm: f32) -> Option<Vec3> {
        let near = self.walker.filter(|walker| {
            let reach = calm * (1.0 + (walker.speed - 2.5).max(0.0) * 0.12).min(3.0);
            (walker.at - p).length() < reach
        });
        near.map(|walker| walker.at).or_else(|| {
            self.alarms.iter().find(|(at, reach)| (*at - p).length() < *reach).map(|alarm| alarm.0)
        })
    }

    /// Nobody would see something of this size appear or vanish here.
    fn unseen(&self, p: Vec3, far: f32) -> bool {
        let Some(eye) = self.eye else {
            return self.walker.is_none_or(|walker| (walker.at - p).length() > far);
        };
        let to = p - eye.position;
        let distance = to.length();
        // Half the diagonal of a wide picture, and a margin.
        let edge = ((eye.fov * 0.5).tan() * 2.1).atan() + 0.15;
        distance > far || distance > 30.0 && to.dot(eye.basis().2) < edge.cos() * distance
    }

    fn focus(&self) -> Vec3 {
        self.eye.map(|eye| eye.position).or(self.walker.map(|walker| walker.at)).unwrap_or(Vec3::ZERO)
    }

    /// A better home for a group than the one it has, if it should move at
    /// all: near the viewer, but nowhere anyone would see it arrive.
    #[allow(clippy::too_many_arguments)]
    fn resettle(&self, sites: &[Vec3], now: Option<usize>, taken: &[usize], range: f32, apart: f32, far: f32) -> Option<usize> {
        let focus = self.focus();
        let distance = |site: &Vec3| flat(*site - focus).length();
        if now.is_some_and(|now| sites.get(now).is_some_and(|site| distance(site) < range)) {
            return None;
        }
        let limit = now.and_then(|now| sites.get(now)).map_or(f32::INFINITY, |site| distance(site) * 0.7);
        sites
            .iter()
            .enumerate()
            .filter(|(index, site)| {
                distance(site) < limit
                    && (now.is_none() || self.unseen(**site, far))
                    && taken.iter().all(|&other| other != *index && flat(sites[other] - **site).length() > apart)
            })
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
            .map(|(index, _)| index)
    }

    /// One tick of flight or swimming. A ledge in the way stops it like a
    /// wall, until it is above the edge.
    fn glide(&self, at: &mut Vec3, velocity: &mut Vec3, margin: f32) {
        let next = *at + *velocity * TICK;
        if self.ground(next) + margin > next.y.max(at.y) && self.ground(next) > self.ground(*at) + 0.02 {
            velocity.y = velocity.y.max(1.5);
            (velocity.x, velocity.z) = (velocity.x * 0.8, velocity.z * 0.8);
            at.y += velocity.y * TICK;
        } else {
            *at = next;
        }
    }

    /// Dry, level and free of obstacles for `radius` around.
    fn standable(&self, p: Vec3, radius: f32, low: f32, high: f32, steep: f32) -> bool {
        let (height, gx, gz) = self.terrain.sample(p.x, p.z);
        (low..high).contains(&height)
            && gx * gx + gz * gz < steep * steep
            && self.colliders.touch(Vec3::new(p.x, height + radius, p.z), radius).is_none()
    }

    fn ground(&self, p: Vec3) -> f32 {
        self.terrain.surface(p.x, p.z).0
    }
}

/// Where each kind of animal could live, found once per island.
#[derive(Debug, Default)]
struct Sites {
    /// Level sand just above the sea, and which way the sea is.
    beaches: Vec<Vec3>,
    seaward: Vec<Vec3>,
    /// Middles of stretches of wood, and places to sit in each: where, and on
    /// which instance.
    woods: Vec<Vec3>,
    perches: Vec<Vec<(Vec3, u32)>>,
    /// Open grass.
    meadows: Vec<Vec3>,
    /// Flower beds, with how they are turned, and flowery meadows.
    blooms: Vec<(Vec3, Option<[f32; 4]>)>,
    shallows: Vec<Vec3>,
    larder: Larder,
}

impl Sites {
    fn survey(world: &World, seed: u64) -> Self {
        const STEP: f32 = 9.0;
        let terrain = &world.terrain;
        let side = (terrain.size / STEP) as i32 - 4;
        let mut cells: Vec<i32> = (0..side * side).collect();
        let mut rng = Rng::new(seed ^ 0x517E);
        for index in (1..cells.len()).rev() {
            cells.swap(index, rng.index(index + 1));
        }
        let mut sites = Self::default();
        for cell in cells {
            let x = ((cell % side) as f32 + rng.unit() - side as f32 * 0.5) * STEP;
            let z = ((cell / side) as f32 + rng.unit() - side as f32 * 0.5) * STEP;
            let (height, gx, gz) = terrain.sample(x, z);
            let at = Vec3::new(x, height, z);
            let slope = (gx * gx + gz * gz).sqrt();
            let apart = |others: &[Vec3], gap: f32| others.iter().all(|other| flat(*other - at).length() > gap);
            if (0.7..1.7).contains(&height) && slope > 0.01 && slope < 0.2 && apart(&sites.beaches, 45.0) {
                let sea = Vec3::new(-gx, 0.0, -gz) / slope;
                let off = at + sea * 30.0;
                if terrain.height(off.x, off.z) < -0.8 {
                    sites.beaches.push(at);
                    sites.seaward.push(sea);
                }
            }
            if (-2.3..-1.2).contains(&height) && slope > 0.01 && apart(&sites.shallows, 45.0) {
                let shore = at + Vec3::new(gx, 0.0, gz) * (18.0 / slope);
                if terrain.height(shore.x, shore.z) > 0.3 {
                    sites.shallows.push(at);
                }
            }
            let [_, _, forest, grass] = terrain.map(x, z);
            if (3.5..90.0).contains(&height) && slope < 0.3 && forest < 0.4 && grass > 0.35
                && flat(at - world.start.0).length() > 34.0 && apart(&sites.meadows, 40.0) {
                let open = (0..8).filter(|side| {
                    let way = toward(*side as f32 * TAU / 8.0, 0.0) * 5.0;
                    let p = Vec3::new(x + way.x, terrain.height(x + way.x, z + way.z) + 0.8, z + way.z);
                    world.colliders.touch(p, 1.0).is_none() && terrain.zones(p.x, p.z, p.y - 0.8)[2] < 0.2
                });
                if open.count() >= 6 {
                    sites.meadows.push(at);
                }
            }
        }
        sites.plant_perches(world, &mut rng);
        let name = |root: u32| world.assets.iter().find(|asset| asset.root == root).map_or("", |asset| asset.name.as_str());
        let beds: Vec<u32> = world.assets.iter().map(|asset| asset.root).filter(|root| ["border", "round bed"].contains(&name(*root))).collect();
        for bed in world.instances.iter().filter(|instance| beds.contains(&instance.root)) {
            sites.blooms.push((Vec3::new(bed.position[0], bed.position[1], bed.position[2]), Some(bed.rotation)));
        }
        sites.blooms.extend(sites.meadows.iter().map(|meadow| (*meadow, None)));
        sites.larder = Larder::stock(world, &sites.meadows, &sites.woods, &sites.beaches, seed);
        sites
    }

    /// Finds branches, boulders and lanterns for small birds to sit on.
    fn plant_perches(&mut self, world: &World, rng: &mut Rng) {
        const CELL: f32 = GROVE;
        let kinds: std::collections::HashMap<u32, &str> = world.assets.iter().map(|asset| (asset.root, asset.name.as_str())).collect();
        let cell = |x: f32, z: f32| ((x / CELL).floor() as i32, (z / CELL).floor() as i32);
        let mut grid: std::collections::HashMap<(i32, i32), Vec<u32>> = std::collections::HashMap::new();
        for (id, instance) in world.instances.iter().enumerate() {
            if !matches!(kinds.get(&instance.root), None | Some(&("bush" | "border" | "round bed" | "ruin" | "pavilion" | "teapot"))) {
                grid.entry(cell(instance.position[0], instance.position[2])).or_default().push(id as u32);
            }
        }
        let mut order: Vec<usize> = (0..world.instances.len()).collect();
        for index in (1..order.len()).rev() {
            order.swap(index, rng.index(index + 1));
        }
        let place = |id: usize| {
            let [x, y, z] = world.instances[id].position;
            Vec3::new(x, y, z)
        };
        // The glade comes first: someone is always there to see them.
        for center in std::iter::once(world.start.0).chain(order.into_iter().map(place)) {
            if self.woods.len() >= 160 {
                break;
            }
            if self.woods.iter().any(|wood| flat(*wood - center).length() < GROVE * 2.2) {
                continue;
            }
            let (cx, cz) = cell(center.x, center.z);
            let near: Vec<u32> = (-1..=1)
                .flat_map(|dz| (-1..=1).map(move |dx| (cx + dx, cz + dz)))
                .filter_map(|key| grid.get(&key))
                .flatten()
                .copied()
                .filter(|id| flat(place(*id as usize) - center).length() < GROVE)
                .collect();
            if near.len() < 9 {
                continue;
            }
            let mut perches = Vec::new();
            for _ in 0..PERCHES * 4 {
                if perches.len() >= PERCHES {
                    break;
                }
                let id = near[rng.index(near.len())];
                let instance = &world.instances[id as usize];
                let at = place(id as usize);
                // Nobody perches on moss or mushrooms.
                let Some(solid) = world.colliders.solid(instance.root) else {
                    continue;
                };
                let top = match solid {
                    Shape::Limbs(_) if kinds.get(&instance.root) == Some(&"lantern") => at + UP * (1.24 * instance.scale),
                    Shape::Limbs(limbs) => {
                        let height = limbs.iter().map(|limb| limb.to.y).fold(0.0, f32::max);
                        let limb = limbs[rng.index(limbs.len())];
                        let level = (limb.to - limb.from).normalized_or(UP).y.abs() < 0.75;
                        if !level || limb.to.y < height * 0.3 || limb.radii.1 > 0.16 {
                            continue;
                        }
                        at + rotate(instance.rotation, limb.from.lerp(limb.to, 0.6) + UP * (limb.radii.1 * 1.05)) * instance.scale
                    }
                    shape => {
                        let above = at + UP * (shape.bounds().2 * instance.scale + 0.5);
                        let fall = world.colliders.sweep(&world.terrain, above, -UP, 0.01, 6.0);
                        if fall >= 6.0 {
                            continue;
                        }
                        above - UP * fall
                    }
                };
                // Dry at any tide, and not inside a bank.
                if top.y > world.terrain.surface(top.x, top.z).0.max(0.9) + 0.02 {
                    perches.push((top, id));
                }
            }
            if perches.len() >= PERCHES / 2 {
                self.woods.push(center);
                self.perches.push(perches);
            }
        }
    }
}

// ----------------------------------------------------------------- modelling

fn soft(color: [f32; 3]) -> ([f32; 3], Material, f32) {
    (color, Material::Silk, 0.0)
}

/// A wing or fin: a thin airfoil hanging along -y with its upper side facing
/// +z. `edges(s)` gives the front and back edge, as x, for s in [0, 1] from
/// root to tip; `paint(s, c, upper)` colours it for c in [0, 1] front to back.
/// Right wings lead with +x, and `side` = -1 mirrors one into a left wing.
fn feathered(
    length: f32, spacing: f32, side: f32, thick: f32, camber: f32,
    edges: impl Fn(f32) -> (f32, f32),
    paint: impl Fn(f32, f32, bool) -> [f32; 3],
) -> Vec<SourceSurfel> {
    let rows = (length / spacing).ceil() as usize;
    let place = |s: f32, c: f32, upper: bool| {
        let (front, back) = edges(s);
        let arch = camber * (front - back) * (4.0 * c * (1.0 - c));
        let half = thick * (1.0 - s * 0.75) * (c * 6.0).min(1.0).sqrt() * (1.0 - c) * 0.5;
        Vec3::new(front + (back - front) * c, -s * length, arch + if upper { half } else { -half })
    };
    let mut surfels = Vec::new();
    for row in 0..rows {
        let s = (row as f32 + 0.5) / rows as f32;
        let (front, back) = edges(s);
        let columns = ((front - back).abs() / spacing).ceil().max(1.0) as usize;
        for column in 0..columns {
            let c = (column as f32 + 0.5) / columns as f32;
            for upper in [true, false] {
                let across = place(s, (c + 0.02).min(1.0), upper) - place(s, (c - 0.02).max(0.0), upper);
                let normal = Vec3::new(across.z, 0.0, -across.x).normalized_or(BACK);
                let normal = if (normal.z > 0.0) == upper { normal } else { -normal };
                let p = place(s, c, upper);
                let mirrored = |v: Vec3| Vec3::new(v.x * side, v.y, v.z);
                surfels.push(SourceSurfel::disc(mirrored(p), mirrored(normal), spacing * 0.78, paint(s, c, upper), Material::Silk));
            }
        }
    }
    surfels
}

/// Shrinks a part whose instances are enlarged by the same factor. Bending
/// ripples grow with length, so stiff things are kept small.
fn shrunk(mut surfels: Vec<SourceSurfel>, factor: f32) -> Vec<SourceSurfel> {
    for surfel in &mut surfels {
        surfel.position = surfel.position / factor;
        surfel.radius /= factor;
    }
    surfels
}

fn mirrored(surfels: &[SourceSurfel]) -> Vec<SourceSurfel> {
    let flip = |v: Vec3| Vec3::new(-v.x, v.y, v.z);
    surfels
        .iter()
        .map(|surfel| SourceSurfel { position: flip(surfel.position), normal: flip(surfel.normal), tangent: flip(surfel.tangent), ..*surfel })
        .collect()
}

/// Petals that drift apart from where an animal lay.
fn petals() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(0x307E);
    (0..110)
        .map(|index| {
            let p = rng.direction() * rng.unit().powf(0.6) * 0.5;
            let color = mix([0.85, 0.3, 0.42], [0.9, 0.8, 0.74], (index % 5) as f32 / 4.0);
            SourceSurfel { closed: false, aspect: 0.62, ..SourceSurfel::disc(p, rng.direction(), rng.range(0.017, 0.03), color, Material::Petal) }
        })
        .collect()
}

// ------------------------------------------------------------------ seabirds

const GULLS: usize = 12;
const FLOCKS: usize = 2;
const GULL_PARTS: usize = 8;
const ARM: f32 = 0.27;
const HAND: f32 = 0.43;
/// Hands are modelled this much smaller; see [`shrunk`].
const HAND_SCALE: f32 = HAND / 0.12;
const PERCH: f32 = 0.185;
const CRUISE: f32 = 9.5;

const WHITE: [f32; 3] = [0.78, 0.78, 0.76];
const MANTLE: [f32; 3] = [0.22, 0.24, 0.28];
const SOOT: [f32; 3] = [0.03, 0.03, 0.034];

fn gull_body() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let trunk = ellipsoid(p, Vec3::new(0.0, 0.0, -0.02), Vec3::new(0.07, 0.068, 0.17));
        let neck = capsule(p, Vec3::new(0.0, 0.01, -0.12), Vec3::new(0.0, 0.03, -0.2), 0.052, 0.04);
        let stern = capsule(p, Vec3::new(0.0, 0.004, 0.08), Vec3::new(0.0, 0.012, 0.19), 0.045, 0.012);
        // The tail is a flat fan.
        let t = ((p.z - 0.13) / 0.15).clamp(0.0, 1.0);
        let fan = (p.x.abs() - 0.022 - 0.045 * t).max((p.y - 0.014).abs() - 0.0055).max(p.z - 0.285 + 1.6 * p.x * p.x).max(0.13 - p.z);
        blend(blend(blend(trunk, neck, 0.05), stern, 0.05), fan * 0.9, 0.02)
    };
    sculpt(shape, Vec3::new(0.0, 0.0, 0.03), 0.3, 0.0072, |p, n| {
        // A grey saddle joins the wings.
        let saddle = smoothstep(0.35, 0.7, n.y) * smoothstep(-0.13, -0.09, p.z) * smoothstep(0.13, 0.09, p.z);
        soft(mix(WHITE, MANTLE, saddle))
    })
}

fn gull_head() -> Vec<SourceSurfel> {
    let bill = |p: Vec3| {
        let upper = capsule(p, Vec3::new(0.0, 0.0, -0.03), Vec3::new(0.0, -0.001, -0.088), 0.0135, 0.0078);
        upper.min(capsule(p, Vec3::new(0.0, -0.003, -0.086), Vec3::new(0.0, -0.013, -0.098), 0.0076, 0.0034))
    };
    let shape = |p: Vec3| {
        let skull = ellipsoid(p, Vec3::new(0.0, 0.006, 0.0), Vec3::new(0.034, 0.036, 0.047));
        let neck = capsule(p, Vec3::new(0.0, -0.004, 0.014), Vec3::new(0.0, -0.085, 0.045), 0.03, 0.05);
        blend(skull, neck, 0.03).min(bill(p))
    };
    sculpt(shape, Vec3::new(0.0, -0.04, 0.0), 0.15, 0.0062, |p, _| {
        let eye = Vec3::new(p.x.abs() - 0.031, p.y - 0.013, p.z + 0.018).length();
        if bill(p) < 0.0015 {
            let spot = p.y < -0.004 && (-0.086..-0.068).contains(&p.z);
            (if spot { [0.5, 0.06, 0.03] } else { [0.72, 0.43, 0.07] }, Material::Solid, 0.0)
        } else if eye < 0.0092 {
            (SOOT, Material::Metal, 0.0)
        } else {
            soft(WHITE)
        }
    })
}

/// From shoulder to wrist, leaning forward.
fn gull_arm(side: f32) -> Vec<SourceSurfel> {
    feathered(
        ARM, 0.0072, side, 0.02, 0.07,
        |s| (0.055 + 0.045 * s, -0.1 + 0.025 * s),
        |_, c, upper| if !upper || c > 0.86 { WHITE } else { mix(MANTLE, [0.17, 0.19, 0.225], smoothstep(0.45, 0.7, c)) },
    )
}

/// From wrist to wingtip, narrowing and sweeping back.
fn gull_hand(side: f32) -> Vec<SourceSurfel> {
    let edges = |s: f32| {
        let front = 0.1 - 0.145 * s.powf(1.7);
        let chord = 0.175 * (1.0 - s).powf(0.62) * (1.0 - 0.32 * s) + 0.012;
        // The tips of the long feathers show as steps.
        let step = 0.007 * smoothstep(0.25, 0.6, s) * ((s * 9.0).fract() - 0.5);
        (front, front - chord - step)
    };
    let paint = |s: f32, c: f32, upper: bool| {
        let dark = smoothstep(0.66, 0.72, s + 0.13 * (1.0 - c));
        let spot = s > 0.9 && s < 0.955;
        let plain = if upper { if c > 0.88 { WHITE } else { MANTLE } } else { WHITE };
        if spot { WHITE } else { mix(plain, SOOT, dark) }
    };
    shrunk(feathered(HAND, 0.0072, side, 0.011, 0.05, edges, paint), HAND_SCALE)
}

/// Both wings folded: a rounded shell over the back that tapers into black
/// tips, which cross above the tail. Shown instead of the spread ones.
fn gull_folded() -> Vec<SourceSurfel> {
    let wing = |p: Vec3, side: f32| {
        let q = Vec3::new(p.x * side, p.y - 0.004 * side, p.z);
        let shell = ellipsoid(q, Vec3::new(0.038, 0.016, -0.028), Vec3::new(0.043, 0.057, 0.122));
        let middle = capsule(q, Vec3::new(0.034, 0.02, 0.0), Vec3::new(0.018, 0.028, 0.17), 0.05, 0.022);
        let tip = capsule(q, Vec3::new(0.02, 0.027, 0.14), Vec3::new(-0.024, 0.043, 0.335), 0.024, 0.0045);
        blend(blend(shell, middle, 0.03), tip, 0.02)
    };
    sculpt(|p| wing(p, 1.0).min(wing(p, -1.0)), Vec3::new(0.0, 0.02, 0.09), 0.27, 0.0066, |p, n| {
        // Long feathers lie along the wing, one over the other.
        let quill = ((p.y * 1.0 - p.z * 0.22 - p.x.abs() * 0.5) * 78.0).fract();
        let line = smoothstep(0.02, 0.06, p.z) * smoothstep(0.16, 0.05, quill);
        let mut color = mix(MANTLE, [0.14, 0.155, 0.185], line * 0.8);
        // The pale edge of the inner feathers, then black with white tips.
        let hem = smoothstep(0.085, 0.1, p.z) * smoothstep(0.15, 0.135, p.z);
        color = mix(color, WHITE, hem.max(smoothstep(-0.55, -0.8, n.y) * smoothstep(0.16, 0.14, p.z)));
        let dark = smoothstep(0.15, 0.158, p.z);
        let spot = [0.236, 0.29].into_iter().any(|at| (p.z - at).abs() < 0.0035);
        soft(if spot { WHITE } else { mix(color, SOOT, dark) })
    })
}

fn gull_leg() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let shank = capsule(p, Vec3::ZERO, Vec3::new(0.0, -0.045, 0.01), 0.018, 0.008);
        let tarsus = capsule(p, Vec3::new(0.0, -0.045, 0.01), Vec3::new(0.0, -0.128, 0.0), 0.006, 0.005);
        let t = (-p.z / 0.045).clamp(0.0, 1.0);
        let web = (p.x.abs() - 0.006 - 0.022 * t).max((p.y + 0.13).abs() - 0.004).max(p.z.abs() - 0.045).max(p.z - 0.004);
        shank.min(tarsus).min(web)
    };
    sculpt(shape, Vec3::new(0.0, -0.065, 0.0), 0.08, 0.0045, |p, _| {
        if p.y > -0.034 { soft(WHITE) } else { ([0.62, 0.33, 0.29], Material::Solid, 0.0) }
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Flight {
    /// Wheeling over the shore.
    Soar,
    /// On the way down to `spot`.
    Land,
    Stand,
    /// Getting away, for this many more seconds.
    Bolt(f32),
    /// Coming down on its prey since this many seconds.
    Stoop(f32),
}

/// What a gull goes after.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Prey {
    Crab(usize),
    Fish(usize),
}

/// How long a gull needs to eat what it caught.
const MEAL: f32 = 7.0;
/// Hunts going on at the same time.
const HUNTERS: usize = 2;

#[derive(Clone, Debug)]
struct Gull {
    life: Life,
    rng: Rng,
    flock: usize,
    size: f32,
    at: Vec3,
    velocity: Vec3,
    yaw: f32,
    pitch: f32,
    bank: f32,
    mode: Flight,
    /// Until it thinks of something else to do.
    timer: f32,
    spot: Vec3,
    /// Circle it flies: radius, height above the sea, sense of turn.
    orbit: (f32, f32, f32),
    /// How hard the wings beat, and where in the beat they are.
    effort: f32,
    beat: f32,
    /// 0 with wings spread, 1 with wings folded.
    fold: f32,
    /// Neck: turn, and 1 when reaching down to peck.
    gaze: f32,
    peck: f32,
    stride: f32,
    /// Frightened, but not yet off: seconds until it is.
    startled: Option<(f32, Vec3)>,
    nature: Nature,
    needs: Needs,
    /// Its own spot on the beach, to rest and sleep on.
    nest: Option<Vec3>,
    /// Came down to look for food at the water's edge.
    foraging: bool,
    prey: Option<Prey>,
    /// Has its prey in the beak.
    caught: bool,
    /// Seconds of eating left.
    meal: f32,
    /// 1 with the head tucked into the feathers of the back.
    tuck: f32,
}

impl Gull {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x6011 ^ (index as u64) << 20);
        Self {
            life: Life::Well,
            flock: index % FLOCKS,
            size: rng.range(1.12, 1.32),
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            bank: 0.0,
            mode: Flight::Soar,
            timer: 0.0,
            spot: Vec3::ZERO,
            orbit: (rng.range(13.0, 34.0), rng.range(9.0, 24.0), if index.is_multiple_of(3) { -1.0 } else { 1.0 }),
            effort: 0.0,
            beat: rng.unit() * TAU,
            fold: 0.0,
            gaze: 0.0,
            peck: 0.0,
            stride: 0.0,
            startled: None,
            nature: Nature::born(seed ^ 0x6011 ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0x6011 ^ (index as u64) << 20),
            nest: None,
            foraging: false,
            prey: None,
            caught: false,
            meal: 0.0,
            tuck: 0.0,
            rng,
        }
    }

    /// Middle of the air the flock circles in.
    fn haunt(&self, here: &Here, home: usize) -> Vec3 {
        let slow = here.time * 0.021 + self.flock as f32 * 2.0;
        let drift = Vec3::new(slow.sin(), 0.0, (slow * 1.31).cos()) * 14.0;
        flat(here.sites.beaches[home] + here.sites.seaward[home] * 24.0) + drift
    }

    /// Puts it where it could have been all along.
    fn place(&mut self, here: &Here, home: usize) {
        let abed = here.day.abed(self.nature);
        let resting = abed || self.rng.unit() < 0.45;
        (self.foraging, self.prey, self.caught, self.meal) = (false, None, false, 0.0);
        self.nest = self.choose_spot(here, home).then_some(self.spot);
        self.tuck = f32::from(abed);
        if resting && self.nest.is_some() {
            self.at = self.spot + UP * (PERCH * self.size);
            self.velocity = Vec3::ZERO;
            self.yaw = self.rng.unit() * TAU;
            (self.mode, self.fold, self.pitch) = (Flight::Stand, 1.0, 0.0);
            self.timer = self.rng.range(8.0, 60.0);
        } else {
            let angle = self.rng.unit() * TAU;
            let out = Vec3::new(angle.cos(), 0.0, angle.sin());
            self.at = self.haunt(here, home) + out * self.orbit.0;
            self.at.y = self.orbit.1 + here.terrain.height(self.at.x, self.at.z).max(0.0);
            self.velocity = UP.cross(out) * (self.orbit.2 * CRUISE);
            self.yaw = yaw_of(self.velocity);
            (self.mode, self.fold) = (Flight::Soar, 0.0);
            self.timer = self.rng.range(15.0, 80.0);
        }
        self.startled = None;
    }

    /// Back to its own spot, unless somebody stands there.
    fn choose_nest(&mut self, here: &Here, home: usize) -> bool {
        self.foraging = false;
        let clear = |p: Vec3| here.walker.is_none_or(|walker| (walker.at - p).length() > 18.0);
        match self.nest.filter(|nest| clear(*nest) && here.standable(*nest, 0.3, here.day.sea + 0.1, 2.6, 0.32)) {
            Some(nest) => {
                self.spot = nest;
                true
            }
            None => self.choose_spot(here, home),
        }
    }

    /// Somewhere along the water's edge.
    fn choose_shallows(&mut self, here: &Here, home: usize) -> bool {
        let (middle, sea) = (here.sites.beaches[home], here.sites.seaward[home]);
        for _ in 0..24 {
            let p = middle + sea * self.rng.range(-4.0, 22.0) + UP.cross(sea) * (16.0 * self.rng.signed());
            let clear = here.walker.is_none_or(|walker| (walker.at - p).length() > 18.0);
            if clear && here.standable(p, 0.3, here.day.sea + 0.04, here.day.sea + 0.4, 0.32) {
                self.spot = Vec3::new(p.x, here.ground(p), p.z);
                self.foraging = true;
                return true;
            }
        }
        false
    }

    fn choose_spot(&mut self, here: &Here, home: usize) -> bool {
        self.foraging = false;
        for _ in 0..12 {
            let angle = self.rng.unit() * TAU;
            let p = here.sites.beaches[home] + Vec3::new(angle.cos(), 0.0, angle.sin()) * (9.0 * self.rng.unit().sqrt());
            let clear = here.walker.is_none_or(|walker| (walker.at - p).length() > 18.0);
            if clear && here.standable(p, 0.3, 0.55, 2.6, 0.32) {
                self.spot = Vec3::new(p.x, here.ground(p), p.z);
                return true;
            }
        }
        false
    }

    fn step(&mut self, here: &Here, home: usize, quarry: Option<Vec3>) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well | Life::Caught(_) => {}
            Life::Fallen(_) => {
                drop_dead(&mut self.at, &mut self.velocity, 0.055 * self.size, here.terrain);
                self.pitch += (0.0 - self.pitch) * ease(3.0);
                self.effort *= 1.0 - ease(8.0);
                self.fold += (0.3 - self.fold) * ease(5.0);
                self.bank += (2.7 * self.orbit.2 - self.bank) * ease(3.5);
                return dissolving;
            }
            Life::Gone(left) => {
                if left <= 0.0 {
                    self.arrive(here, home);
                }
                return false;
            }
        }
        self.timer -= TICK;
        let standing = self.mode == Flight::Stand;
        if self.startled.is_none() && !matches!(self.mode, Flight::Bolt(_)) {
            let wary = if standing { 12.0 } else if self.mode == Flight::Land { 11.0 } else { 6.0 };
            if let Some(from) = here.danger(self.at, wary * self.nature.nerve()) {
                self.startled = Some((self.rng.range(0.02, 0.4), from));
            }
        }
        if let Some((delay, from)) = &mut self.startled {
            *delay -= TICK;
            if *delay <= 0.0 {
                let away = flat(self.at - *from).normalized_or(toward(self.yaw, 0.0));
                if standing {
                    self.velocity = away * 1.6 + UP * 2.6;
                }
                self.mode = Flight::Bolt(self.rng.range(3.0, 5.0));
                (self.spot, self.startled) = (*from, None);
                (self.foraging, self.meal) = (false, 0.0);
                if !self.caught {
                    self.prey = None;
                }
            }
        }
        if standing {
            self.stand(here, home);
        } else {
            self.needs.pass(self.nature, &here.day, TICK);
            self.fly(here, home, quarry);
        }
        false
    }

    /// Comes flying in from beyond what anyone can see.
    fn arrive(&mut self, here: &Here, home: usize) {
        let haunt = self.haunt(here, home);
        let away = flat(haunt - here.focus()).normalized_or(here.sites.seaward[home]);
        let from = here.focus() + away * 210.0 + UP * 25.0;
        if here.unseen(from, 200.0) {
            self.life = Life::Well;
            self.needs.renew();
            self.at = Vec3::new(from.x, from.y.max(here.terrain.height(from.x, from.z) + 25.0), from.z);
            self.velocity = -away * CRUISE;
            self.yaw = yaw_of(self.velocity);
            (self.mode, self.fold, self.bank, self.pitch) = (Flight::Soar, 0.0, 0.0, 0.0);
            self.timer = self.rng.range(20.0, 50.0);
            (self.prey, self.caught, self.meal, self.foraging, self.tuck) = (None, false, 0.0, false, 0.0);
        }
    }

    /// Settles what to do next after a while in the air.
    fn decide(&mut self, here: &Here, home: usize) {
        self.timer = self.rng.range(12.0, 30.0);
        let abed = here.day.abed(self.nature);
        let down = if abed {
            self.choose_nest(here, home)
        } else if self.caught {
            // A quiet place for the meal.
            self.timer = 3.0;
            self.choose_spot(here, home)
        } else if self.needs.peckish(&here.day) {
            // Soon again: `hunt` may find it something better meanwhile.
            self.timer = self.rng.range(6.0, 12.0);
            let chance = if here.day.low_water() { 0.6 } else { 0.25 };
            self.rng.unit() < chance && self.choose_shallows(here, home)
        } else {
            (self.needs.weary(&here.day) || self.rng.unit() < 0.35) && self.choose_nest(here, home)
        };
        if down {
            self.mode = Flight::Land;
        }
    }

    /// Where the head is joined on, and how it is turned.
    fn head(&self) -> (Vec3, [f32; 4]) {
        let limp = self.life.limp();
        let upright = self.fold * (1.0 - limp);
        let low = self.peck * upright;
        let tuck = self.tuck * upright;
        let neck = Vec3::new(0.0, 0.03, -0.215)
            .lerp(Vec3::new(0.0, 0.118, -0.175), upright)
            .lerp(Vec3::new(0.0, -0.04, -0.235), low)
            .lerp(Vec3::new(0.012, 0.078, -0.135), tuck);
        // Asleep, it looks back over its shoulder.
        let turn = -self.gaze * (1.0 - low) * (1.0 - tuck) + 2.75 * tuck;
        (neck, compose(quaternion(UP, turn), quaternion(RIGHT, -low - 0.7 * limp - 0.25 * tuck)))
    }

    fn beak(&self) -> Vec3 {
        let (neck, turn) = self.head();
        self.at + rotate(attitude(self.yaw, self.pitch, self.bank), neck + rotate(turn, Vec3::new(0.0, -0.012, -0.1))) * self.size
    }

    fn fly(&mut self, here: &Here, home: usize, quarry: Option<Vec3>) {
        self.tuck *= 1.0 - ease(8.0);
        // The ground ahead decides how high it has to be.
        let ahead = self.at + flat(self.velocity) * 1.6;
        let ground = |p: Vec3| {
            let trees = if here.terrain.map(p.x, p.z)[2] > 0.1 { 16.0 } else { 0.0 };
            here.terrain.height(p.x, p.z).max(here.day.sea) + trees
        };
        let floor = ground(self.at).max(ground(ahead));
        let mut agile = 1.3;
        let mut limit = 11.0;
        let mut tight = 0.0;
        let beating: f32;
        let wanted;
        match self.mode {
            Flight::Bolt(left) => {
                let away = flat(self.at - self.spot).normalized_or(toward(self.yaw, 0.0));
                let sea = here.sites.seaward[home];
                wanted = (away + sea * 0.6).normalized_or(away) * 10.5 + UP * if self.at.y > floor + 16.0 { 0.0 } else { 4.2 };
                (agile, beating) = (2.4, 1.0);
                self.mode = Flight::Bolt(left - TICK);
                if left <= 0.0 {
                    self.mode = Flight::Soar;
                    self.timer = self.rng.range(15.0, 40.0);
                }
            }
            Flight::Stoop(since) => {
                let to = quarry.map_or(Vec3::ZERO, |prey| prey - self.at);
                let level = flat(to).length();
                let diving = level < 8.0;
                // Gone, out of reach, or already past it.
                if quarry.is_none() || since > 16.0 || diving && to.y > -0.05 {
                    self.miss();
                }
                self.mode = if self.prey.is_some() { Flight::Stoop(since + TICK) } else { Flight::Soar };
                if diving {
                    wanted = to.normalized_or(-UP) * 12.5;
                    (agile, limit, tight, beating) = (5.0, 42.0, 0.42, 0.0);
                } else {
                    // First over it, and then down.
                    let high = (floor + 6.5).max(self.at.y + to.y + 6.5);
                    wanted = flat(to) / level.max(1.0e-3) * 10.5 + UP * ((high - self.at.y) * 0.8).clamp(-5.0, 3.0);
                    (agile, limit, beating) = (2.6, 18.0, 0.5);
                }
            }
            Flight::Land => {
                let to = self.spot + UP * (PERCH * self.size) - self.at;
                let level = flat(to).length();
                if to.length() < 0.06 {
                    self.at = self.at + to;
                    self.velocity = Vec3::ZERO;
                    self.mode = Flight::Stand;
                    self.timer = if self.foraging { 45.0 } else { self.rng.range(25.0, 60.0) };
                    self.meal = if self.caught { MEAL } else { 0.0 };
                    return;
                }
                let speed = (level * 0.55 + to.y.abs() * 0.5).clamp(0.35, CRUISE);
                // In over the water, then down a gentle slope.
                let glide = (level * 0.24 + to.y).clamp(-3.0, 3.0);
                let sink = if level > 2.5 { UP * glide } else { UP * (to.y * 1.6) };
                wanted = flat(to).normalized_or(Vec3::ZERO) * speed.min(level * 1.8 + 0.12) + sink;
                agile = 1.2 + 4.5 * smoothstep(14.0, 2.0, level);
                beating = smoothstep(7.0, 2.0, level);
            }
            _ => {
                let from = self.at - self.haunt(here, home);
                let distance = flat(from).length();
                let out = flat(from).normalized_or(RIGHT);
                let around = UP.cross(out) * self.orbit.2;
                let inward = ((distance - self.orbit.0) / 14.0).clamp(-0.8, 1.6);
                let breathe = 4.0 * (here.time * 0.13 + self.orbit.0).sin();
                let height = (self.orbit.1 + breathe).max(floor + 7.0);
                let climb = ((height - self.at.y) * 0.3).clamp(-2.2, 2.6);
                wanted = (around - out * inward).normalized_or(around) * CRUISE + UP * climb;
                // A few beats now and then, and whenever it has to climb.
                let habit = (here.time * 0.37 + self.orbit.0 * 7.0).sin() * (here.time * 0.23 + self.orbit.1).sin();
                beating = smoothstep(0.7, 1.6, climb).max(smoothstep(0.34, 0.5, habit) * 0.75);
                let late = here.day.abed(self.nature) && self.timer < 30.0;
                if (self.timer <= 0.0 || late) && distance < self.orbit.0 + 30.0 {
                    self.decide(here, home);
                }
            }
        }
        let mut change = (wanted - self.velocity) * ease(agile);
        // Birds bank into turns; they do not swerve.
        change = change * (limit * TICK / change.length().max(1.0e-6)).min(1.0);
        self.velocity = self.velocity + change;
        here.glide(&mut self.at, &mut self.velocity, 0.08);
        // After a fish it breaks the surface for a moment.
        let plunging = matches!((self.mode, self.prey), (Flight::Stoop(_), Some(Prey::Fish(_))));
        let lowest = if plunging { here.ground(self.at) + 0.1 } else { here.surface(self.at) + PERCH * self.size };
        if self.at.y < lowest {
            self.at.y += (lowest - self.at.y).min(6.0 * TICK);
            self.velocity.y = self.velocity.y.max(0.6);
        }
        let speed = flat(self.velocity).length();
        let turn = turn_between(self.yaw, yaw_of(self.velocity)) * smoothstep(0.2, 1.2, speed);
        let turned = turn * ease(7.0);
        self.yaw = (self.yaw + turned).rem_euclid(TAU);
        let lean = (turned / TICK * speed / GRAVITY).atan().clamp(-0.95, 0.95);
        self.bank += (lean - self.bank) * ease(3.5);
        // Slow flight is steep and hard work.
        let slow = smoothstep(6.0, 1.5, speed);
        let climb = self.velocity.y.atan2(speed.max(3.0));
        self.pitch += (climb * 0.75 + 0.55 * slow - self.pitch) * ease(5.0);
        self.effort += (beating.max(slow) - self.effort) * ease(4.0);
        self.fold += (tight - self.fold) * ease(9.0);
        self.beat = (self.beat + TICK * TAU * (2.2 + 1.3 * self.effort)).rem_euclid(TAU);
        self.peck *= 1.0 - ease(8.0);
        self.gaze *= 1.0 - ease(4.0);
    }

    /// The prey got away.
    fn miss(&mut self) {
        (self.prey, self.caught) = (None, false);
        self.timer = self.rng.range(8.0, 16.0);
    }

    /// Up and away of its own accord.
    fn lift_off(&mut self, wait: f32) {
        self.velocity = toward(self.yaw, 0.0) * 1.4 + UP * 2.4;
        (self.mode, self.foraging) = (Flight::Soar, false);
        self.timer = wait;
    }

    fn stand(&mut self, here: &Here, home: usize) {
        let abed = here.day.abed(self.nature) && self.meal <= 0.0;
        self.fold += (1.0 - self.fold) * ease(6.0);
        self.effort *= 1.0 - ease(6.0);
        self.bank *= 1.0 - ease(8.0);
        self.pitch *= 1.0 - ease(6.0);
        self.tuck += (f32::from(abed && !self.foraging) - self.tuck) * ease(1.5);
        // Look about, take a few steps, pick something up.
        let mood = (here.time * 0.11 + self.orbit.0 * 3.0).sin();
        let glance = ((here.time * 0.7 + self.orbit.1).sin() * 2.0).clamp(-1.0, 1.0) * 0.5;
        self.gaze += (if abed { 0.0 } else { glance } - self.gaze) * ease(3.0);
        let beat = 0.5 + 0.5 * (here.time * 5.0 + self.orbit.0).sin();
        let mut walking = mood > 0.72 && !abed;
        let mut dip = if (0.45..0.6).contains(&mood) && !abed { beat.powi(2) } else { 0.0 };
        let mut steer = 0.35 * (here.time * 0.5 + self.orbit.0).sin();
        if self.meal > 0.0 {
            // Tears at what it caught.
            self.meal -= TICK;
            (walking, dip) = (false, 0.55 + 0.45 * beat);
            if self.meal <= 0.0 {
                self.needs.eat(1.0);
                self.timer = self.rng.range(15.0, 40.0);
            }
        } else if self.foraging {
            // Follows the water's edge, with a stop for every find.
            let find = (here.time * 0.9 + self.orbit.1).sin() > 0.1;
            (walking, dip) = (!find, if find { beat.powi(2) } else { 0.0 });
            let above = here.ground(self.at) - here.day.sea;
            let sea = here.sites.seaward[home];
            let along = UP.cross(sea) * self.orbit.2;
            let way = along + sea * ((above - 0.2) * 5.0).clamp(-1.5, 1.5);
            steer = turn_between(self.yaw, yaw_of(way)).clamp(-1.2, 1.2);
            self.needs.pass(self.nature, &here.day, TICK);
            let full = find && self.needs.eat(TICK / 9.0);
            if full || self.timer <= 0.0 || abed {
                self.lift_off(if abed { 0.0 } else { 8.0 });
                return;
            }
        } else if abed {
            self.needs.sleep(TICK);
        } else {
            self.needs.rest(TICK);
        }
        self.peck += (dip - self.peck) * ease(12.0);
        let pace = if walking { 0.32 } else { 0.0 };
        self.velocity = self.velocity + (toward(self.yaw, 0.0) * pace - self.velocity) * ease(5.0);
        let speed = self.velocity.length();
        self.stride = (self.stride + speed * TICK / 0.17 * TAU).rem_euclid(TAU);
        let next = self.at + self.velocity * TICK;
        if walking {
            let probe = next + toward(self.yaw, 0.0) * 0.5;
            if here.standable(probe, 0.25, here.day.sea + 0.02, 2.7, 0.35) {
                (self.at.x, self.at.z) = (next.x, next.z);
                self.yaw += steer * TICK;
            } else {
                self.yaw += 1.2 * TICK;
            }
        }
        // The tide lifts it off its feet, and it floats.
        let wanted = (here.ground(self.at) + PERCH * self.size).max(here.day.sea + 0.05);
        self.at.y += (wanted - self.at.y) * ease(12.0);
        if self.timer <= 0.0 && !abed && self.meal <= 0.0 {
            self.timer = self.rng.range(8.0, 30.0) * (0.6 + 0.8 * self.nature.lazy);
            let hungry = self.needs.peckish(&here.day);
            if hungry || self.needs.tired < 0.2 && self.rng.unit() < 0.6 {
                let wait = if hungry { 3.0 } else { self.rng.range(20.0, 50.0) };
                self.lift_off(wait);
            }
        }
    }

    fn doing(&self, here: &Day) -> &'static str {
        let crab = matches!(self.prey, Some(Prey::Crab(_)));
        match self.mode {
            Flight::Bolt(_) => "getting away",
            Flight::Stoop(_) if crab => "stooping on a crab",
            Flight::Stoop(_) => "diving for a fish",
            Flight::Stand if self.meal > 0.0 => if crab { "eating a crab" } else { "eating a fish" },
            _ if self.caught => if crab { "carrying off a crab" } else { "carrying off a fish" },
            Flight::Stand | Flight::Land if self.foraging => "following the water's edge for food",
            Flight::Stand if self.tuck > 0.3 => "asleep on its own spot",
            Flight::Stand => "resting on its own spot",
            Flight::Land => "coming home to its own spot",
            Flight::Soar if self.needs.peckish(here) => "looking for something to eat",
            Flight::Soar => "wheeling over the shore",
        }
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>) {
        let limp = self.life.limp();
        // Asleep it lies down on the sand.
        let sunk = UP * (0.105 * self.size * self.tuck * self.fold);
        let body = Frame { at: self.at - sunk, turn: attitude(self.yaw, self.pitch, self.bank), scale: self.size * self.life.size() };
        let hidden = if self.life.size() <= 0.0 { Instance::HIDDEN } else { 0 };
        let start = out.len();
        out.push(body.part(roots[0], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
        let (neck, turn) = self.head();
        out.push(body.part(roots[1], neck, turn));
        // A stroke rolls from the shoulder out to the tip.
        let (stroke, trail) = (self.beat.sin(), (self.beat - 1.05).sin());
        let work = self.effort * (1.0 - limp);
        let lift = 0.13 + 0.62 * work * stroke - 0.5 * limp;
        let flex = lift - 0.24 + 0.1 * work + 0.52 * work * trail;
        let curl = -0.9 + 2.4 * work * -(self.beat - 0.5).cos() + if self.mode == Flight::Soar { 0.35 * self.bank.abs() } else { 0.0 };
        let shut = self.fold > 0.93 && limp <= 0.0;
        if shut {
            out.push(body.part(roots[7], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
            out.extend([4, 3, 5].map(|part| Instance { flags: Instance::HIDDEN, ..body.part(roots[part], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]) }));
        }
        for (index, side) in [(0, 1.0), (1, -1.0)].into_iter().filter(|_| !shut) {
            let shoulder = Vec3::new(0.042 * side, 0.034, -0.055);
            let open = |angle: f32, sweep: f32| Vec3::new(side * angle.cos() * sweep.cos(), angle.sin(), sweep.sin());
            let over = |angle: f32| Vec3::new(-side * angle.sin(), angle.cos(), 0.0);
            let f = smoothstep(0.0, 1.0, self.fold);
            let arm = open(lift, -0.16 + 0.1 * work).lerp(Vec3::new(side * 0.02, 0.02, 1.0), f).normalized_or(BACK);
            let arm_top = over(lift).lerp(Vec3::new(side, 0.7, 0.0), f);
            // Folded, they lie on the back and overlap along its middle.
            let wrist = (shoulder + arm * ARM).lerp(Vec3::new(side * 0.034, 0.04, -0.035), f);
            let shoulder = shoulder.lerp(Vec3::new(side * 0.028, 0.034, -0.055), f);
            let hand = open(flex, 0.2 - 0.25 * work * stroke.max(0.0) + 0.1).lerp(Vec3::new(-side * 0.07, -0.015, 1.0), f).normalized_or(BACK);
            let hand_top = over(flex).lerp(Vec3::new(side, 0.75, 0.0), f);
            out.push(body.part(roots[2 + index], shoulder, spread_wing(arm, arm_top)));
            let mut tip = body.part(roots[4 + index], wrist, spread_wing(hand, hand_top));
            tip.scale *= HAND_SCALE;
            out.push(bent(tip, 0.0, curl * (1.0 - f)));
        }
        for (index, side) in [(0, 1.0), (1, -1.0)] {
            // Tucked back under the tail in flight, down to walk and to land.
            let landing = smoothstep(4.0, 1.5, (self.spot - self.at).length()) * f32::from(self.mode == Flight::Land);
            let down = self.fold.max(landing) * (1.0 - limp);
            let step = (self.stride + index as f32 * PI).sin() * (self.velocity.length() * 2.2).min(0.5) * f32::from(self.mode == Flight::Stand);
            let swing = -1.45 * (1.0 - down * (1.0 - self.tuck)) - self.pitch * down + step;
            out.push(body.part(roots[6], Vec3::new(0.026 * side, -0.052, 0.025), quaternion(RIGHT, swing)));
        }
        for part in &mut out[start..] {
            part.flags |= hidden;
        }
    }

    fn touched(&self, blow: &Blow) -> bool {
        let turn = attitude(self.yaw, self.pitch, self.bank);
        let at = |local: Vec3| self.at + rotate(turn, local) * self.size;
        let span = 1.0 - self.fold;
        [(Vec3::ZERO, 0.1), (Vec3::new(0.0, 0.03, -0.2), 0.06), (Vec3::new(0.0, 0.01, 0.17), 0.05),
            (Vec3::new(0.3 * span, 0.05, 0.0), 0.08), (Vec3::new(-0.3 * span, 0.05, 0.0), 0.08)]
            .into_iter()
            .any(|(local, radius)| cut_by(blow, at(local), radius * self.size))
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        self.velocity = self.velocity * 0.4 + blow.motion() * 1.4 + UP * 1.1;
    }
}

// --------------------------------------------------------------------- crabs

const CRABS: usize = 8;
const CRAB_PARTS: usize = 6;
/// Height of the shell above the sand.
const BELLY: f32 = 0.047;

fn crab_paint(p: Vec3, normal: Vec3) -> ([f32; 3], Material, f32) {
    let speckle = fbm3(p * 90.0, 3, 5);
    let shell = mix([0.17, 0.05, 0.028], [0.4, 0.14, 0.06], smoothstep(-0.25, 0.3, speckle));
    let pale = smoothstep(-0.1, -0.7, normal.y);
    (mix(shell, [0.66, 0.5, 0.36], pale), Material::Solid, 0.0)
}

fn crab_body() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        // Wider in front than behind, with a scalloped front edge.
        let narrow = Vec3::new(p.x / (1.0 - 0.9 * p.z.max(-0.02)), p.y, p.z);
        let shell = ellipsoid(narrow, Vec3::ZERO, Vec3::new(0.074, 0.029, 0.053));
        let stalk = capsule(q, Vec3::new(0.02, 0.01, -0.042), Vec3::new(0.023, 0.036, -0.052), 0.0045, 0.0066);
        let elbow = Vec3::new(0.094, 0.006, -0.062);
        let wrist = Vec3::new(0.072, 0.008, -0.098);
        let arm = capsule(q, Vec3::new(0.055, 0.0, -0.03), elbow, 0.011, 0.013).min(capsule(q, elbow, wrist, 0.012, 0.013));
        let palm = ellipsoid(q, Vec3::new(0.056, 0.01, -0.113), Vec3::new(0.025, 0.017, 0.019));
        // Two fingers that almost close.
        let upper = capsule(q, Vec3::new(0.046, 0.017, -0.122), Vec3::new(0.012, 0.012, -0.142), 0.0085, 0.003);
        let lower = capsule(q, Vec3::new(0.05, 0.002, -0.12), Vec3::new(0.014, 0.001, -0.135), 0.007, 0.003);
        blend(shell, arm, 0.008).min(blend(palm, arm, 0.006)).min(upper).min(lower).min(stalk)
    };
    sculpt(shape, Vec3::new(0.0, 0.0, -0.04), 0.13, 0.0052, |p, normal| {
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        if (q - Vec3::new(0.023, 0.037, -0.052)).length() < 0.0078 {
            (SOOT, Material::Metal, 0.0)
        } else if q.z < -0.128 {
            ([0.72, 0.6, 0.48], Material::Solid, 0.0)
        } else {
            crab_paint(p, normal)
        }
    })
}

/// Every other leg of the right side.
fn crab_legs(set: usize) -> Vec<SourceSurfel> {
    let legs: Vec<[Vec3; 4]> = (0..2)
        .map(|index| {
            let z = -0.024 + 0.0185 * (index * 2 + set) as f32;
            [
                Vec3::new(0.055, -0.002, z), Vec3::new(0.108, 0.03, z * 2.0 - 0.004),
                Vec3::new(0.146, 0.006, z * 2.8), Vec3::new(0.166, -BELLY, z * 3.2),
            ]
        })
        .collect();
    let shape = |p: Vec3| {
        legs.iter()
            .map(|[hip, knee, shin, tip]| {
                capsule(p, *hip, *knee, 0.0085, 0.0075).min(capsule(p, *knee, *shin, 0.0072, 0.0055)).min(capsule(p, *shin, *tip, 0.0052, 0.002))
            })
            .fold(f32::INFINITY, f32::min)
    };
    sculpt(shape, Vec3::new(0.11, 0.0, 0.0), 0.13, 0.0045, |p, normal| {
        let (color, material, relief) = crab_paint(p, normal);
        (mix(color, [0.7, 0.55, 0.4], smoothstep(-0.015, -0.04, p.y) * 0.7), material, relief)
    })
}

/// The mouth of a burrow, and the balls of sand its owner carried out.
fn burrow() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(0xB0220);
    let mut surfels: Vec<SourceSurfel> = (0..60)
        .map(|index| {
            let (r, angle) = (0.062 * ((index as f32 + 0.5) / 60.0).sqrt(), index as f32 * 2.399_963);
            let p = Vec3::new(r * angle.cos(), 0.007, r * angle.sin());
            SourceSurfel::disc(p, UP, 0.012, [0.03, 0.024, 0.018], Material::Solid)
        })
        .collect();
    for index in 0..150 {
        // A fan to one side, and a low rim all round.
        let rim = index < 60;
        let angle = if rim { rng.unit() * TAU } else { 0.85 * rng.signed() };
        let r = if rim { rng.range(0.06, 0.085) } else { rng.range(0.08, 0.27) };
        let size = rng.range(0.006, 0.012);
        let middle = Vec3::new(r * angle.cos(), size * 0.6, r * angle.sin());
        let shade = rng.range(0.8, 1.1);
        for step in 0..9 {
            let y = 1.0 - step as f32 / 8.0 * 1.3;
            let turn = step as f32 * 2.399_963;
            let across = (1.0 - y * y).max(0.0).sqrt();
            let out = Vec3::new(across * turn.cos(), y, across * turn.sin());
            surfels.push(SourceSurfel::disc(middle + out * size, out, size * 0.75, [0.4 * shade, 0.34 * shade, 0.255 * shade], Material::Solid));
        }
    }
    surfels
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Task {
    /// Wandering about near its burrow.
    Idle,
    /// On the way to food, or eating.
    Eat(Option<Food>),
    /// Into the burrow, to rest or to sleep.
    Home,
    /// Into the burrow, because of something, for this many seconds.
    Hide(f32),
}

#[derive(Clone, Debug)]
struct Crab {
    life: Life,
    rng: Rng,
    size: f32,
    at: Vec3,
    velocity: Vec3,
    up: Vec3,
    yaw: f32,
    target: Vec3,
    /// Rest left before the next outing.
    timer: f32,
    stride: f32,
    hurried: f32,
    /// 1 once it lies on its back.
    over: f32,
    nature: Nature,
    needs: Needs,
    burrow: Vec3,
    /// 1 when it is out of sight in there.
    sunk: f32,
    task: Task,
    /// Where it eats next.
    plate: Vec3,
    index: usize,
}

impl Crab {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xC2AB ^ (index as u64) << 20);
        Self {
            life: Life::Well,
            size: rng.range(0.7, 1.5),
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            up: UP,
            yaw: rng.unit() * TAU,
            target: Vec3::ZERO,
            timer: rng.range(0.5, 5.0),
            stride: 0.0,
            hurried: 0.0,
            over: 0.0,
            nature: Nature::born(seed ^ 0xC2AB ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0xC2AB ^ (index as u64) << 20),
            burrow: Vec3::ZERO,
            sunk: 0.0,
            task: Task::Idle,
            plate: Vec3::ZERO,
            index,
            rng,
        }
    }

    fn walkable(&self, here: &Here, p: Vec3) -> bool {
        here.standable(p, 0.16, here.day.sea + 0.03, 2.2, 0.45) && self.drop_at(here, p) < 0.14
    }

    /// How far the ground falls beneath its legs: the rims of the tide pools
    /// have steps that the slope of the beach does not show.
    fn drop_at(&self, here: &Here, p: Vec3) -> f32 {
        let levels = [(0.0, 0.0), (0.1, 0.0), (-0.1, 0.0), (0.0, 0.1), (0.0, -0.1)].map(|(x, z)| here.ground(p + Vec3::new(x, 0.0, z)));
        levels.iter().fold(f32::MIN, |high, &level| high.max(level)) - levels.iter().fold(f32::MAX, |low, &level| low.min(level))
    }

    /// Digs a burrow above the tide and starts out from there.
    fn place(&mut self, here: &Here, home: usize) -> bool {
        for _ in 0..30 {
            let angle = self.rng.unit() * TAU;
            let middle = here.sites.beaches[home] + here.sites.seaward[home] * 2.0;
            let p = middle + Vec3::new(angle.cos(), 0.0, angle.sin()) * (8.0 * self.rng.unit().sqrt());
            if self.walkable(here, p) && here.ground(p) > 0.6 {
                self.at = Vec3::new(p.x, here.ground(p), p.z);
                self.burrow = self.at;
                self.sunk = f32::from(here.day.abed(self.nature));
                self.task = if self.sunk > 0.0 { Task::Home } else { Task::Idle };
                (self.target, self.velocity, self.over) = (self.at, Vec3::ZERO, 0.0);
                self.up = here.terrain.normal(p.x, p.z);
                return true;
            }
        }
        false
    }

    /// Picks somewhere to go: `away` from danger, `towards` a place, or
    /// anywhere near its burrow.
    fn choose(&mut self, here: &Here, away: Option<Vec3>, towards: Option<Vec3>) {
        let homewards = flat(self.burrow - self.at);
        let mut best = (f32::NEG_INFINITY, self.at);
        let stuck = !self.walkable(here, self.at);
        for option in 0..9 {
            let angle = self.rng.unit() * TAU;
            let mut way = Vec3::new(angle.cos(), 0.0, angle.sin());
            let mut reach = if away.is_some() { self.rng.range(2.0, 4.0) } else { self.rng.range(0.4, 2.2) };
            if let (8, Some(goal)) = (option, towards) {
                let to = flat(goal - self.at);
                (way, reach) = (to.normalized_or(way), to.length().min(3.0));
            }
            let clear = (1..=4).all(|part| stuck && part < 4 || self.walkable(here, self.at + way * (reach * part as f32 / 4.0)));
            let score = match (away, towards) {
                (Some(from), _) => flat(self.at - from).normalized_or(way).dot(way) * 3.0,
                (_, Some(goal)) => -flat(goal - self.at - way * reach).length() - 0.4 * self.rng.unit(),
                _ => homewards.dot(way) * 0.12 + self.rng.unit(),
            };
            if clear && score > best.0 {
                best = (score, self.at + way * reach);
            }
        }
        self.target = best.1;
    }

    /// Settles what to do next.
    fn decide(&mut self, here: &Here, home: usize) {
        self.timer = self.rng.range(0.4, 5.0);
        if here.day.abed(self.nature) || self.needs.weary(&here.day) {
            self.task = Task::Home;
        } else if self.needs.peckish(&here.day) {
            // Mostly its favourite heap of weed or pool; else it sifts the sand.
            let table = &here.sites.larder.beaches[home];
            let pick = if self.rng.unit() < 0.6 { self.index * 5 } else { self.rng.index(97) };
            let plate = table.get(pick % table.len().max(1));
            let round = Vec3::new(self.rng.signed(), 0.0, self.rng.signed()) * 0.35;
            let near = self.burrow + here.sites.seaward[home] * 2.5 + round * 4.0;
            self.plate = plate.map_or(near, |plate| plate.at + round);
            self.task = Task::Eat(plate.map(|plate| plate.food));
            self.timer = 30.0;
        } else {
            self.task = Task::Idle;
            self.choose(here, None, None);
        }
    }

    fn flee(&mut self, here: &Here, from: Vec3) {
        let to = flat(self.burrow - self.at);
        let blocked = flat(from - self.at).normalized_or(UP).dot(to.normalized_or(UP)) > 0.6;
        if to.length() < 7.0 && !blocked {
            self.task = Task::Hide(self.rng.range(5.0, 16.0) * self.nature.nerve());
        } else {
            self.task = Task::Idle;
            self.choose(here, Some(from), None);
        }
        self.hurried = self.rng.range(0.6, 1.1);
    }

    fn step(&mut self, here: &Here, home: usize, hawks: &[Vec3]) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well => {}
            // Whoever holds it moves it.
            Life::Caught(_) => return false,
            Life::Fallen(_) => {
                drop_dead(&mut self.at, &mut self.velocity, 0.0, here.terrain);
                self.over += (1.0 - self.over) * ease(6.0);
                return dissolving;
            }
            Life::Gone(left) => {
                // The next one was in the burrow all along.
                if left <= 0.0 && self.walkable(here, self.burrow) {
                    (self.life, self.at, self.sunk) = (Life::Well, self.burrow, 1.0);
                    self.needs.renew();
                    (self.velocity, self.over, self.target) = (Vec3::ZERO, 0.0, self.burrow);
                    self.task = Task::Hide(4.0);
                }
                return false;
            }
        }
        self.hurried = (self.hurried - TICK).max(0.0);
        let abed = here.day.abed(self.nature);
        let sight = 5.0 + 5.0 * (1.0 - self.nature.bold);
        let threat = here.danger(self.at, 4.5 * self.nature.nerve())
            .or_else(|| hawks.iter().copied().find(|hawk| (*hawk - self.at).length() < sight));
        if let Some(from) = threat {
            match &mut self.task {
                Task::Hide(left) => *left = left.max(4.0),
                _ if self.sunk > 0.5 => self.task = Task::Hide(5.0),
                _ if self.hurried <= 0.0 => self.flee(here, from),
                _ => {}
            }
            if matches!(self.task, Task::Hide(_)) {
                self.hurried = self.hurried.max(0.3);
            }
        }
        let inside = flat(self.burrow - self.at).length() < 0.07;
        let homebound = matches!(self.task, Task::Home | Task::Hide(_));
        self.sunk += (f32::from(homebound && inside) - self.sunk) * ease(if self.hurried > 0.0 { 14.0 } else { 3.0 });
        self.timer -= TICK;
        match self.task {
            Task::Home if inside => {
                if abed {
                    self.needs.sleep(TICK);
                } else {
                    self.needs.rest(TICK);
                    if self.needs.tired <= 0.0 {
                        self.task = Task::Idle;
                    }
                }
            }
            Task::Hide(left) => {
                self.needs.pass(self.nature, &here.day, TICK);
                self.task = if left > 0.0 { Task::Hide(if inside { left - TICK } else { left - TICK * 0.3 }) } else { Task::Idle };
            }
            _ => self.needs.pass(self.nature, &here.day, TICK),
        }
        let eating = matches!(self.task, Task::Eat(_)) && flat(self.plate - self.at).length() < 0.6;
        if eating && self.needs.eat(TICK / 10.0) || eating && self.timer <= 0.0 {
            self.task = Task::Idle;
        } else if matches!(self.task, Task::Eat(_)) && self.timer <= 0.0 {
            // No way there: the sand it stands on has to do.
            (self.task, self.plate, self.timer) = (Task::Eat(None), self.at, 15.0);
        }
        let mut to = flat(self.target - self.at);
        if homebound {
            // Straight in if it can; `choose` finds the way around things.
            if flat(self.burrow - self.at).length() < 3.0 && to.length() < 0.05 {
                self.target = self.burrow;
            } else if to.length() < 0.05 {
                self.choose(here, None, Some(self.burrow));
            }
            to = flat(self.target - self.at);
        }
        let distance = to.length();
        let mut wanted = Vec3::ZERO;
        if distance > 0.04 && self.sunk < 0.6 {
            // Sideways, whichever side is nearer.
            let way = yaw_of(to);
            let turn = [PI * 0.5, -PI * 0.5].map(|side| turn_between(self.yaw, way + side));
            let turn = if turn[0].abs() < turn[1].abs() { turn[0] } else { turn[1] };
            self.yaw = (self.yaw + turn.clamp(-7.0 * TICK, 7.0 * TICK)).rem_euclid(TAU);
            let pace = if self.hurried > 0.0 { 1.9 } else { 0.55 };
            wanted = to / distance * (pace * smoothstep(0.7, 0.2, turn.abs())).min(distance * 6.0);
        } else if eating {
            // A little further every now and then.
            if self.rng.unit() < TICK * 0.5 {
                self.target = self.at + Vec3::new(self.rng.signed(), 0.0, self.rng.signed()) * 0.15;
            }
        } else if matches!(self.task, Task::Eat(_)) {
            self.choose(here, None, Some(self.plate));
            let left = flat(self.plate - self.at).length();
            if left < 2.5 && flat(self.plate - self.target).length() > left - 0.05 {
                // Too steep from here: what has gathered at the rim will do.
                (self.plate, self.target, self.timer) = (self.at, self.at, 15.0);
            }
        } else if self.task == Task::Idle && self.timer <= 0.0 {
            self.decide(here, home);
        }
        self.velocity = self.velocity + (wanted - self.velocity) * ease(16.0);
        let next = self.at + self.velocity * TICK;
        if self.walkable(here, next) || !self.walkable(here, self.at) {
            self.at = next;
        } else {
            (self.velocity, self.target) = (Vec3::ZERO, self.at);
        }
        let (height, gx, gz) = here.terrain.surface(self.at.x, self.at.z);
        // It may have been dropped from the air.
        let fall = if self.at.y > height + 0.3 { 6.0 } else { 2.5 };
        self.at.y += (height - self.at.y).clamp(-fall * TICK, 2.5 * TICK);
        self.up = self.up.lerp(Vec3::new(-gx, 1.0, -gz).normalized_or(UP), ease(12.0)).normalized_or(UP);
        // Signed by the side it goes to.
        let side = self.velocity.dot(Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin()));
        self.stride = (self.stride + side * TICK / (0.085 * self.size) * TAU).rem_euclid(TAU);
        false
    }

    fn turn(&self) -> [f32; 4] {
        let forward = toward(self.yaw, 0.0);
        let right = forward.cross(self.up).normalized_or(RIGHT);
        let level = from_frame(right, self.up, right.cross(self.up));
        compose(level, quaternion(BACK, self.over * PI))
    }

    fn eating(&self) -> bool {
        matches!(self.task, Task::Eat(_)) && flat(self.plate - self.at).length() < 0.6 && self.life.well()
    }

    fn doing(&self, day: &Day) -> &'static str {
        match self.task {
            _ if matches!(self.life, Life::Caught(_)) => "in the beak of a gull",
            Task::Hide(_) if self.sunk > 0.5 => "hiding in its burrow",
            Task::Hide(_) => "running for its burrow",
            Task::Home if self.sunk > 0.5 => if day.abed(self.nature) { "asleep in its burrow" } else { "resting in its burrow" },
            Task::Home => "going home to its burrow",
            Task::Eat(_) if !self.eating() => "on its way to food",
            Task::Eat(Some(Food::Pool)) => "picking through a tide pool",
            Task::Eat(Some(_)) => "picking through the drift line",
            Task::Eat(None) => "sifting the sand",
            Task::Idle if self.hurried > 0.0 => "scuttling away",
            Task::Idle => "wandering near its burrow",
        }
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>) {
        let size = self.size * self.life.size();
        let body = Frame { at: self.at + self.up * (self.size * (BELLY + 0.004 * (self.stride * 2.0).sin() - 0.17 * self.sunk)), turn: self.turn(), scale: size };
        let start = out.len();
        // It nods while it picks things up.
        let picking = f32::from(self.eating()) * 0.12 * (self.needs.hunger * 420.0).sin();
        let body = Frame { turn: compose(body.turn, quaternion(RIGHT, picking)), ..body };
        out.push(body.part(roots[0], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
        let going = smoothstep(0.02, 0.2, self.velocity.length()) * (1.0 - self.over);
        for (index, side) in [(0, 1.0f32), (1, 1.0), (2, -1.0), (3, -1.0)] {
            let phase = self.stride + (index % 2) as f32 * PI;
            let lift = phase.sin().max(0.0) * 0.016 * going;
            let reach = Vec3::new(-phase.cos() * 0.02 * going, lift, 0.0);
            // Upside down, the legs curl in.
            let curl = quaternion(BACK, -side * (0.6 * self.over));
            out.push(body.part(roots[1 + index], reach, curl));
        }
        if size <= 0.0 || self.sunk > 0.985 {
            out[start..].iter_mut().for_each(|part| part.flags |= Instance::HIDDEN);
        }
        let round = quaternion(UP, self.index as f32 * 2.4);
        out.push(moving(roots[5], self.burrow, round, 0.75 + 0.25 * self.size));
    }

    fn touched(&self, blow: &Blow) -> bool {
        self.sunk < 0.5 && cut_by(blow, self.at + self.up * (BELLY * self.size), 0.12 * self.size)
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        self.velocity = flat(blow.motion()) * 0.8 + UP * 1.6;
    }
}

// ----------------------------------------------------------------- songbirds

const FINCHES: usize = 14;
const PARTIES: usize = 2;
const FINCH_PARTS: usize = 3;
const FINCH_WING: f32 = 0.115;
/// From the middle of the body to the toes.
const TOES: f32 = 0.062;
const PERCHES: usize = 48;
const GROVE: f32 = 26.0;

/// Two kinds: a rusty-breasted brown one, and a blue and yellow one. In flight
/// (not `perched`) the legs are drawn up out of sight.
fn finch_body(kind: usize, perched: bool) -> Vec<SourceSurfel> {
    let bill = |p: Vec3| {
        let upper = capsule(p, Vec3::new(0.0, 0.041, -0.068), Vec3::new(0.0, 0.037, -0.09), 0.0068, 0.0012);
        upper.min(capsule(p, Vec3::new(0.0, 0.037, -0.066), Vec3::new(0.0, 0.0352, -0.086), 0.005, 0.001))
    };
    let shape = |p: Vec3| {
        let trunk = ellipsoid(p, Vec3::new(0.0, 0.0, 0.002), Vec3::new(0.03, 0.032, 0.05));
        let head = ellipsoid(p, Vec3::new(0.0, 0.041, -0.047), Vec3::new(0.0238, 0.024, 0.027));
        // A thin fan with a shallow fork.
        let t = ((p.z - 0.035) / 0.095).clamp(0.0, 1.0);
        let fork = p.z - 0.128 + 0.017 * (1.0 - (p.x.abs() / 0.02).min(1.0));
        let sag = p.y - 0.004 + 9.0 * p.x * p.x * t;
        let tail = (p.x.abs() - 0.0085 - 0.0165 * t * t).max(sag.abs() - 0.0025).max(fork).max(0.03 - p.z);
        let rump = capsule(p, Vec3::new(0.0, 0.002, 0.03), Vec3::new(0.0, 0.004, 0.068), 0.021, 0.006);
        blend(blend(blend(trunk, head, 0.017), rump, 0.02), tail * 0.85, 0.006).min(bill(p))
    };
    let mut surfels = sculpt(shape, Vec3::new(0.0, 0.0, 0.02), 0.115, 0.0032, |p, _| {
        let eye = Vec3::new(p.x.abs() - 0.0205, p.y - 0.046, p.z + 0.058).length();
        if eye < 0.0048 {
            return (SOOT, Material::Metal, 0.0);
        }
        if bill(p) < 0.0008 {
            return (if kind == 0 { [0.12, 0.09, 0.06] } else { [0.06, 0.06, 0.065] }, Material::Solid, 0.0);
        }
        let (back, breast, belly) = if kind == 0 {
            ([0.14, 0.1, 0.065], [0.48, 0.17, 0.055], [0.5, 0.46, 0.4])
        } else {
            ([0.13, 0.18, 0.15], [0.56, 0.47, 0.15], [0.58, 0.53, 0.32])
        };
        let front = smoothstep(0.014, -0.028, p.z);
        let under = smoothstep(0.012, -0.008, p.y - 0.25 * (-p.z - 0.02).max(0.0) - 0.012);
        let mut color = mix(back, mix(belly, breast, front), under);
        if p.z < -0.026 && p.y > 0.022 {
            if kind == 0 {
                // The red reaches up over the face, as far as the eye.
                let face = smoothstep(-0.052, -0.06, p.z) * smoothstep(0.058, 0.052, p.y);
                color = mix(back, breast, face.max(smoothstep(0.034, 0.026, p.y) * front));
            } else if p.y > 0.0535 {
                color = [0.07, 0.15, 0.3];
            } else if p.y > 0.028 {
                // White cheeks, and a dark line through the eye.
                color = if (p.y - 0.046).abs() < 0.0028 { SOOT } else { [0.66, 0.66, 0.62] };
            }
        }
        if p.z > 0.066 {
            let feather = ((p.x.abs() * 230.0).fract() - 0.5).abs() * 0.5;
            color = mix(color, if kind == 0 { [0.075, 0.055, 0.04] } else { [0.06, 0.1, 0.16] }, 0.6 + feather);
        }
        soft(color)
    });
    if perched {
        let toes = |p: Vec3| {
            let q = Vec3::new(p.x.abs(), p.y, p.z);
            let (hip, hock, foot) = (Vec3::new(0.012, -0.024, 0.006), Vec3::new(0.0125, -0.041, 0.0165), Vec3::new(0.0135, 0.0025 - TOES, 0.003));
            let shank = capsule(q, hip, hock, 0.0052, 0.0019).min(capsule(q, hock, foot, 0.0016, 0.0015));
            let grip = [Vec3::new(-0.005, -0.001, -0.012), Vec3::new(0.001, -0.001, -0.014), Vec3::new(0.007, -0.001, -0.011), Vec3::new(0.0, -0.001, 0.01)];
            grip.into_iter().map(|toe| capsule(q, foot, foot + toe, 0.0014, 0.0009)).fold(shank, f32::min)
        };
        surfels.extend(sculpt(toes, Vec3::new(0.0, -0.043, 0.004), 0.032, 0.0013, |p, _| {
            if p.y > -0.034 { soft(if kind == 0 { [0.4, 0.34, 0.28] } else { [0.5, 0.45, 0.25] }) } else { ([0.15, 0.1, 0.075], Material::Solid, 0.0) }
        }));
    }
    surfels
}

fn finch_wing(kind: usize, side: f32) -> Vec<SourceSurfel> {
    let edges = |s: f32| {
        let front = 0.022 - 0.045 * s * s;
        let step = 0.005 * ((s * 8.0).fract() - 0.5) * smoothstep(0.3, 0.6, s);
        (front, front - 0.056 * (1.0 - s).powf(0.42) * (1.0 - 0.15 * s) - 0.004 - step)
    };
    feathered(FINCH_WING, 0.0036, side, 0.006, 0.07, edges, |s, c, upper| {
        let (coat, bar, edge) = if kind == 0 { ([0.14, 0.1, 0.066], [0.36, 0.28, 0.2], [0.065, 0.05, 0.038]) } else { ([0.075, 0.15, 0.26], [0.62, 0.63, 0.6], [0.05, 0.075, 0.11]) };
        if !upper {
            return mix(coat, [0.5, 0.48, 0.45], 0.7);
        }
        if (0.4..0.5).contains(&(c + 0.12 * s)) && s < 0.62 { bar } else { mix(coat, edge, smoothstep(0.35, 0.75, c.max(s))) }
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Errand {
    Idle,
    Sing,
    Eat(Food),
    Rest,
    Roost,
}

#[derive(Clone, Debug)]
struct Finch {
    life: Life,
    rng: Rng,
    party: usize,
    kind: usize,
    size: f32,
    at: Vec3,
    velocity: Vec3,
    yaw: f32,
    pitch: f32,
    bank: f32,
    /// The perch it sits on or flies to, and the tree or rock it belongs to.
    perch: (Vec3, u32),
    sitting: bool,
    timer: f32,
    beat: f32,
    effort: f32,
    fold: f32,
    /// Seconds left of getting away, and from what.
    fright: (f32, Vec3),
    startled: Option<(f32, Vec3)>,
    index: usize,
    /// Which way it faces next.
    look: f32,
    nature: Nature,
    needs: Needs,
    /// What it came to its perch for.
    errand: Errand,
    /// 1 with its feathers fluffed up for the night.
    puff: f32,
    dip: f32,
}

impl Finch {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xF17C ^ (index as u64) << 20);
        let party = index % PARTIES;
        Self {
            life: Life::Well,
            party,
            kind: party % 2,
            size: rng.range(1.1, 1.35),
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            bank: 0.0,
            perch: (Vec3::ZERO, 0),
            sitting: true,
            timer: 0.0,
            beat: rng.unit() * TAU,
            effort: 0.0,
            fold: 1.0,
            fright: (0.0, Vec3::ZERO),
            startled: None,
            index,
            look: rng.unit() * TAU,
            nature: Nature::born(seed ^ 0xF17C ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0xF17C ^ (index as u64) << 20),
            errand: Errand::Idle,
            puff: 0.0,
            dip: 0.0,
            rng,
        }
    }

    fn seat(&self) -> Vec3 {
        self.perch.0 + UP * (TOES * self.size)
    }

    /// A perch near `around`, clear of danger, that can be reached in the open.
    fn choose_perch(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3], shun: Option<Vec3>, direct: bool) -> bool {
        let perches = &here.sites.perches[home];
        let mut best = (f32::INFINITY, None);
        for _ in 0..7 {
            let perch = perches[self.rng.index(perches.len())];
            let near = |p: Vec3, reach: f32| (perch.0 - p).length() < reach;
            if here.colliders.is_cut(perch.1) || shun.is_some_and(|from| near(from, 17.0))
                || here.walker.is_some_and(|walker| near(walker.at, 9.0)) || near(self.at, 1.5)
                || taken.iter().enumerate().any(|(other, at)| other != self.index && near(*at, 0.3)) {
                continue;
            }
            let score = (perch.0 - around).length() + self.rng.range(0.0, 9.0);
            if score >= best.0 {
                continue;
            }
            let to = perch.0 - self.at;
            let length = to.length();
            if direct && here.colliders.sweep(here.terrain, self.at + UP * 0.1, to / length, 0.05, length - 0.6) < length - 0.7 {
                continue;
            }
            best = (score, Some(perch));
        }
        if let Some(perch) = best.1 {
            self.perch = perch;
        }
        best.1.is_some()
    }

    /// Its own perch by day, or the one it sleeps on; not when somebody else
    /// sits there or stands close.
    fn choose_own(&mut self, here: &Here, home: usize, taken: &[Vec3], roost: bool) -> bool {
        let perches = &here.sites.perches[home];
        let perch = perches[(self.index / PARTIES * 3 + usize::from(roost)) % perches.len()];
        let free = !here.colliders.is_cut(perch.1)
            && here.walker.is_none_or(|walker| (walker.at - perch.0).length() > 9.0)
            && taken.iter().enumerate().all(|(other, at)| other == self.index || (*at - perch.0).length() > 0.3);
        if free {
            self.perch = perch;
        }
        free
    }

    /// A place on the ground beside something to eat.
    fn choose_food(&mut self, here: &Here, home: usize, taken: &[Vec3]) -> bool {
        let table = &here.sites.larder.woods[home];
        for attempt in 0..5 {
            // Its favourite first.
            let pick = if attempt == 0 && self.rng.unit() < 0.6 { self.index * 3 } else { self.rng.index(97) };
            let Some(plate) = table.get(pick % table.len().max(1)) else { return false };
            let angle = self.rng.unit() * TAU;
            let p = plate.at + Vec3::new(angle.cos(), 0.0, angle.sin()) * (plate.reach + 0.1);
            let p = Vec3::new(p.x, here.ground(p), p.z);
            let free = p.y > here.day.sea + 0.2
                && here.colliders.touch(p + UP * 0.12, 0.1).is_none()
                && here.walker.is_none_or(|walker| (walker.at - p).length() > 10.0)
                && taken.iter().enumerate().all(|(other, at)| other == self.index || (*at - p).length() > 0.3);
            let to = p + UP * 0.2 - self.at;
            let length = to.length();
            if free && length > 0.3 && here.colliders.sweep(here.terrain, self.at + UP * 0.1, to / length, 0.05, length - 0.3) >= length - 0.4 {
                self.perch = (p, plate.plant);
                self.errand = Errand::Eat(plate.food);
                self.look = angle + PI * 0.5;
                return true;
            }
        }
        false
    }

    /// Settles where to go next. False to stay.
    fn decide(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3]) -> bool {
        self.timer = self.rng.range(1.5, 9.0);
        if here.day.abed(self.nature) {
            let away = self.errand != Errand::Roost;
            self.errand = Errand::Roost;
            let own = away && (self.choose_own(here, home, taken, true) || self.choose_perch(here, home, around, taken, None, true));
            return own && (self.seat() - self.at).length() > 0.1;
        }
        if self.needs.peckish(&here.day) {
            if self.choose_food(here, home, taken) {
                return true;
            }
            if self.rng.unit() < 0.4 {
                // Nothing within reach but what lives in the bark.
                self.errand = Errand::Eat(Food::Bark);
                return false;
            }
        }
        if here.day.dawn() && self.rng.unit() < 0.5 || self.needs.weary(&here.day) {
            self.timer = self.rng.range(12.0, 30.0);
            let own = self.choose_own(here, home, taken, false);
            self.errand = if self.needs.weary(&here.day) { Errand::Rest } else if own { Errand::Sing } else { Errand::Idle };
            return own && (self.seat() - self.at).length() > 0.1;
        }
        self.errand = Errand::Idle;
        self.choose_perch(here, home, around, taken, None, true)
    }

    fn doing(&self) -> &'static str {
        match self.errand {
            _ if self.fright.0 > 0.0 => "getting away",
            Errand::Roost if self.sitting => "asleep on its own branch",
            Errand::Roost => "flying home to sleep",
            Errand::Sing if self.sitting => "singing from its favourite perch",
            Errand::Rest if self.sitting => "resting on its perch",
            Errand::Sing | Errand::Rest => "flying to its favourite perch",
            Errand::Eat(_) if !self.sitting => "flying down to feed",
            Errand::Eat(Food::Bark) => "picking insects off the bark",
            Errand::Eat(Food::Bush) => "picking berries under a bush",
            Errand::Eat(Food::Mushrooms) => "pecking at mushrooms",
            Errand::Eat(Food::Flowers) => "picking seeds from a flower bed",
            Errand::Eat(_) => "pecking for seeds",
            Errand::Idle if self.sitting => "looking about",
            Errand::Idle => "darting to another perch",
        }
    }

    fn place(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3]) {
        (self.startled, self.fright.0, self.velocity) = (None, 0.0, Vec3::ZERO);
        let abed = here.day.abed(self.nature);
        (self.errand, self.puff) = if abed { (Errand::Roost, 1.0) } else { (Errand::Idle, 0.0) };
        if !(abed && self.choose_own(here, home, taken, true)) && !self.choose_perch(here, home, around, taken, None, false) {
            // Failing all else, one of its own.
            let perches = &here.sites.perches[home];
            self.perch = perches[self.index % perches.len()];
        }
        (self.at, self.sitting, self.fold, self.pitch, self.bank) = (self.seat(), true, 1.0, 0.35, 0.0);
        self.timer = self.rng.range(1.0, 9.0);
    }

    fn step(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3]) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well | Life::Caught(_) => {}
            Life::Fallen(_) => {
                drop_dead(&mut self.at, &mut self.velocity, 0.026 * self.size, here.terrain);
                self.effort *= 1.0 - ease(8.0);
                self.fold += (0.45 - self.fold) * ease(5.0);
                self.pitch *= 1.0 - ease(4.0);
                self.bank += (2.8 - self.bank) * ease(4.0);
                return dissolving;
            }
            Life::Gone(left) => {
                if left <= 0.0 && here.unseen(here.sites.woods[home], 110.0) {
                    self.life = Life::Well;
                    self.needs.renew();
                    self.place(here, home, around, taken);
                }
                return false;
            }
        }
        if self.startled.is_none() && self.fright.0 <= 0.0 && let Some(from) = here.danger(self.at, 6.0 * self.nature.nerve()) {
            self.startled = Some((self.rng.range(0.0, 0.25), from));
        }
        // A tree that was struck shakes them all out, wherever they sat.
        if self.sitting && here.colliders.is_cut(self.perch.1) && self.startled.is_none() {
            self.startled = Some((0.0, self.at - UP * 3.0));
        }
        if let Some((delay, from)) = &mut self.startled {
            *delay -= TICK;
            if *delay <= 0.0 {
                self.errand = Errand::Idle;
                self.fright = (self.rng.range(1.0, 1.7), *from);
                if self.sitting {
                    let jump = Vec3::new(self.rng.signed(), 0.0, self.rng.signed());
                    self.velocity = flat(self.at - *from).normalized_or(jump) * 2.5 + jump * 1.5 + UP * 3.0;
                }
                (self.sitting, self.startled) = (false, None);
            }
        }
        if self.sitting {
            self.sit(here, home, around, taken);
        } else {
            self.dart(here, home, around, taken);
        }
        false
    }

    fn sit(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3]) {
        self.velocity = Vec3::ZERO;
        self.fold += (1.0 - self.fold) * ease(14.0);
        self.effort *= 1.0 - ease(14.0);
        self.bank *= 1.0 - ease(10.0);
        let abed = here.day.abed(self.nature) && self.errand == Errand::Roost;
        let t = here.time * 9.0 + self.index as f32;
        let mut peck = 0.0;
        match self.errand {
            Errand::Roost if abed => self.needs.sleep(TICK),
            Errand::Rest => {
                self.needs.rest(TICK);
                self.timer = self.timer.min(if self.needs.tired <= 0.0 { 0.0 } else { 60.0 });
            }
            Errand::Eat(_) => {
                self.needs.pass(self.nature, &here.day, TICK);
                // A few pecks, a look around, a few more.
                let busy = (here.time * 1.3 + self.index as f32 * 1.7).sin() > -0.3;
                peck = if busy { t.sin().max(0.0) } else { 0.0 };
                self.timer = if self.needs.eat(TICK / 13.0) { 0.0 } else { 1.0 };
            }
            _ => self.needs.pass(self.nature, &here.day, TICK),
        }
        self.dip += (peck - self.dip) * ease(26.0);
        self.puff += (f32::from(abed) - self.puff) * ease(1.5);
        // Singing, the head goes back and trembles with every verse.
        let song = if self.errand == Errand::Sing && (here.time * 0.9 + self.index as f32).sin() > -0.2 { 0.3 + 0.05 * (t * 4.0).sin() } else { 0.0 };
        self.pitch += (0.42 + song - 0.95 * self.dip - 0.25 * self.puff - self.pitch) * ease(if self.dip > 0.0 { 26.0 } else { 9.0 });
        self.at = self.at + (self.seat() - self.at) * ease(14.0);
        // Quick little turns, with pauses in between.
        if !abed && self.rng.unit() < TICK * 0.8 {
            self.look = self.yaw + self.rng.signed() * if peck > 0.0 { 0.6 } else { 1.6 };
        }
        self.yaw = (self.yaw + turn_between(self.yaw, self.look) * ease(16.0)).rem_euclid(TAU);
        self.timer -= TICK;
        if self.timer <= 0.0 && self.decide(here, home, around, taken) {
            self.sitting = false;
            let to = (self.seat() - self.at).normalized_or(UP);
            self.velocity = to * 2.0 + UP * 1.6;
        }
    }

    fn dart(&mut self, here: &Here, home: usize, around: Vec3, taken: &[Vec3]) {
        self.needs.pass(self.nature, &here.day, TICK);
        self.puff *= 1.0 - ease(12.0);
        self.dip = 0.0;
        let mut agile = 4.5;
        let wanted;
        let burst = (self.beat * 0.09).sin();
        let to = self.seat() - self.at;
        let distance = to.length();
        if self.fright.0 > 0.0 {
            self.fright.0 -= TICK;
            let away = flat(self.at - self.fright.1).normalized_or(toward(self.yaw, 0.0));
            wanted = away * 9.5 + UP * 4.5;
            if self.fright.0 <= 0.0 && !self.choose_perch(here, home, around, taken, Some(self.fright.1), false) {
                self.fright.0 = 0.4;
            }
        } else {
            if distance < 0.05 {
                self.at = self.at + to;
                (self.sitting, self.look) = (true, self.yaw);
                if self.errand == Errand::Idle {
                    self.timer = self.rng.range(1.5, 9.0);
                }
                return;
            }
            // Bounding flight: a burst of beats, then a short dip.
            let speed = (distance * 3.2).clamp(0.5, 8.5);
            let hop = smoothstep(2.0, 6.0, distance) * (1.6 * burst + 0.12 * distance.min(12.0));
            wanted = to / distance * speed + UP * hop;
            agile += 9.0 * smoothstep(4.0, 1.0, distance);
        }
        let mut change = (wanted - self.velocity) * ease(agile);
        change = change * (45.0 * TICK / change.length().max(1.0e-6)).min(1.0);
        self.velocity = self.velocity + change;
        here.glide(&mut self.at, &mut self.velocity, 0.04);
        let landing = distance < 0.9 && self.fright.0 <= 0.0;
        let lowest = here.surface(self.at) + if landing { TOES * self.size * 0.95 } else { 0.12 };
        if self.at.y < lowest {
            self.at.y += (lowest - self.at.y).min(7.0 * TICK);
            self.velocity.y = self.velocity.y.max(0.8);
        }
        // Around trunks, not through them, except where it means to sit.
        if (distance > 1.2 || self.fright.0 > 0.0) && let Some(contact) = here.colliders.touch(self.at, 0.12) {
            self.at = self.at + contact.normal * contact.depth.min(6.0 * TICK);
            let into = self.velocity.dot(contact.normal).min(0.0);
            self.velocity = self.velocity - contact.normal * (into * 0.9);
        }
        let speed = flat(self.velocity).length();
        let turned = turn_between(self.yaw, yaw_of(self.velocity)) * smoothstep(0.2, 1.5, speed) * ease(14.0);
        self.yaw = (self.yaw + turned).rem_euclid(TAU);
        self.bank += ((turned / TICK * speed / GRAVITY).atan().clamp(-1.1, 1.1) - self.bank) * ease(8.0);
        let arriving = smoothstep(1.6, 0.4, distance) * f32::from(self.fright.0 <= 0.0);
        self.pitch += (self.velocity.y.atan2(speed.max(2.0)) * 0.7 + 0.5 * arriving - self.pitch) * ease(9.0);
        let beating = if self.fright.0 > 0.0 || burst > -0.25 || arriving > 0.1 { 1.0 } else { 0.0 };
        self.effort += (beating - self.effort) * ease(18.0);
        self.fold += (0.75 * (1.0 - beating) - self.fold) * ease(16.0);
        self.beat += TICK * TAU * 9.5;
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>) {
        let limp = self.life.limp();
        let size = self.size * self.life.size();
        // Fluffed up into a ball, it covers its feet.
        let body = Frame {
            at: self.at - UP * (0.016 * self.puff * self.size), turn: attitude(self.yaw, self.pitch, self.bank), scale: size * (1.0 + 0.14 * self.puff),
        };
        let start = out.len();
        let kind = &roots[self.kind * 4..self.kind * 4 + 4];
        // Legs come down just before landing.
        let legs = self.sitting || limp > 0.0 || self.fright.0 <= 0.0 && (self.seat() - self.at).length() < 0.5;
        out.push(body.part(kind[usize::from(!legs)], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
        let stroke = self.beat.sin() * self.effort * (1.0 - limp);
        let lift = 0.2 + 0.95 * stroke - 0.5 * limp;
        for (index, side) in [(0, 1.0f32), (1, -1.0)] {
            let f = smoothstep(0.0, 1.0, self.fold);
            let sweep = 0.12 - 0.25 * stroke;
            let open = Vec3::new(side * lift.cos() * sweep.cos(), lift.sin(), sweep.sin());
            let span = open.lerp(Vec3::new(-side * 0.05, -0.1, 1.0), f).normalized_or(BACK);
            let top = Vec3::new(-side * lift.sin(), lift.cos(), 0.0).lerp(Vec3::new(side, 0.9, 0.0), f);
            let joint = Vec3::new(side * 0.02, 0.014, -0.014).lerp(Vec3::new(side * 0.018, 0.016, -0.026), f);
            out.push(body.part(kind[2 + index], joint, spread_wing(span, top)));
        }
        if size <= 0.0 {
            out[start..].iter_mut().for_each(|part| part.flags |= Instance::HIDDEN);
        }
    }

    fn touched(&self, blow: &Blow) -> bool {
        cut_by(blow, self.at, 0.09 * self.size)
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        self.velocity = self.velocity * 0.3 + blow.motion() * 1.2 + UP;
    }
}

// ---------------------------------------------------------------------- deer

const HERD: usize = 6;
/// The herd as a whole is neither bold nor lazy.
const EVEN: Nature = Nature { bold: 0.5, lazy: 0.5 };
const DEER_PARTS: usize = 12;
/// Height of the middle of the barrel, and lengths of the neck and legs.
const BARREL: f32 = 0.8;
const NECK: f32 = 0.47;
const FORELEG: (f32, f32) = (0.33, 0.36);
const HINDLEG: (f32, f32) = (0.48, 0.4);
/// Joints of the legs on the right, and where the hooves stand.
const ELBOW: Vec3 = Vec3::new(0.082, -0.13, -0.3);
const HIP: Vec3 = Vec3::new(0.082, 0.0, 0.31);
const FOREFOOT: Vec3 = Vec3::new(0.09, -BARREL, -0.31);
const HINDFOOT: Vec3 = Vec3::new(0.095, -BARREL, 0.37);
const THROAT: Vec3 = Vec3::new(0.0, 0.11, -0.44);

const COAT: [f32; 3] = [0.24, 0.135, 0.068];
const SPINE: [f32; 3] = [0.13, 0.07, 0.035];
const CREAM: [f32; 3] = [0.6, 0.5, 0.38];
const HOOF: [f32; 3] = [0.035, 0.028, 0.022];

/// Fur is never one flat colour.
fn brindle(p: Vec3, color: [f32; 3]) -> [f32; 3] {
    let k = 1.0 + 0.32 * fbm3(Vec3::new(p.x * 26.0, p.y * 26.0, p.z * 9.0), 3, 77);
    color.map(|c| c * k)
}

fn deer_torso() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        let chest = ellipsoid(p, Vec3::new(0.0, -0.03, -0.27), Vec3::new(0.128, 0.195, 0.22));
        let barrel = ellipsoid(p, Vec3::new(0.0, 0.0, 0.04), Vec3::new(0.138, 0.158, 0.37));
        let rump = ellipsoid(p, Vec3::new(0.0, 0.025, 0.31), Vec3::new(0.125, 0.16, 0.2));
        let shoulder = ellipsoid(q, Vec3::new(0.078, -0.05, -0.29), Vec3::new(0.056, 0.17, 0.095));
        let haunch = ellipsoid(q, Vec3::new(0.074, -0.03, 0.33), Vec3::new(0.062, 0.17, 0.135));
        let neck = capsule(p, Vec3::new(0.0, 0.03, -0.32), THROAT, 0.12, 0.092);
        let trunk = blend(blend(chest, barrel, 0.12), rump, 0.1);
        blend(blend(blend(trunk, neck, 0.09), shoulder, 0.05), haunch, 0.06)
    };
    sculpt(shape, Vec3::new(0.0, -0.02, 0.0), 0.56, 0.0135, |p, n| {
        let mut color = mix(COAT, SPINE, smoothstep(0.75, 0.97, n.y));
        color = mix(color, CREAM, smoothstep(-0.55, -0.85, n.y));
        // A pale patch behind, edged with dark hair.
        let patch = smoothstep(0.45, 0.8, n.z) * smoothstep(0.1, 0.07, p.x.abs());
        color = mix(brindle(p, color), CREAM, patch);
        // Rows of white spots along the flanks.
        let (row, along) = ((p.y + 0.4) / 0.058, p.z / 0.062 + 0.5 * ((p.y + 0.4) / 0.058).floor());
        let jitter = |k: f32| (((row.floor() * 12.99 + along.floor() * 78.2 + k).sin() * 437.5).fract() - 0.5) * 0.4;
        let spot = Vec3::new(row.fract() - 0.5 + jitter(0.0), along.fract() - 0.5 + jitter(5.0), 0.0).length();
        if spot < 0.21 && (-0.05..0.14).contains(&p.y) && p.z > -0.24 && p.z < 0.42 && n.y < 0.9 {
            color = [0.7, 0.62, 0.5];
        }
        soft(color)
    })
}

fn deer_neck() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let column = capsule(p, Vec3::new(0.0, 0.02, 0.0), Vec3::new(0.0, 0.02 - NECK, 0.0), 0.098, 0.053);
        // Deeper from front to back than it is wide.
        let ridge = capsule(p, Vec3::new(0.0, 0.0, 0.035), Vec3::new(0.0, 0.06 - NECK, 0.016), 0.07, 0.044);
        let throat = capsule(p, Vec3::new(0.0, 0.0, -0.045), Vec3::new(0.0, 0.04 - NECK, -0.016), 0.07, 0.042);
        blend(blend(column, ridge, 0.04), throat, 0.04)
    };
    sculpt(shape, Vec3::new(0.0, -0.2, 0.0), 0.32, 0.0115, |p, n| {
        let color = mix(mix(COAT, SPINE, smoothstep(0.7, 0.98, n.z)), CREAM, smoothstep(-0.8, -0.97, n.z) * smoothstep(-0.12, -0.3, p.y));
        soft(brindle(p, color))
    })
}

fn deer_head(antlers: bool) -> Vec<SourceSurfel> {
    let ear = |q: Vec3| {
        let r = Vec3::new(q.x, q.y, (q.z - 0.02) * 2.2);
        let base = capsule(r, Vec3::new(0.04, 0.055, 0.0), Vec3::new(0.095, 0.092, 0.0), 0.014, 0.034);
        base.min(capsule(r, Vec3::new(0.095, 0.092, 0.0), Vec3::new(0.158, 0.13, 0.0), 0.034, 0.007)) * 0.55
    };
    let horn = |q: Vec3| {
        if !antlers {
            return f32::INFINITY;
        }
        let points = [
            (Vec3::new(0.03, 0.06, 0.0), Vec3::new(0.075, 0.2, 0.09), 0.017, 0.013),
            (Vec3::new(0.075, 0.2, 0.09), Vec3::new(0.17, 0.35, 0.11), 0.013, 0.012),
            (Vec3::new(0.17, 0.35, 0.11), Vec3::new(0.16, 0.52, 0.0), 0.012, 0.006),
            (Vec3::new(0.038, 0.09, 0.015), Vec3::new(0.055, 0.17, -0.12), 0.012, 0.004),
            (Vec3::new(0.12, 0.27, 0.1), Vec3::new(0.12, 0.37, -0.05), 0.011, 0.004),
            (Vec3::new(0.17, 0.35, 0.11), Vec3::new(0.21, 0.5, 0.13), 0.011, 0.004),
        ];
        points.into_iter().map(|(a, b, ra, rb)| capsule(q, a, b, ra, rb)).fold(f32::INFINITY, f32::min)
    };
    let shape = |p: Vec3| {
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        let skull = ellipsoid(p, Vec3::new(0.0, 0.014, -0.035), Vec3::new(0.054, 0.058, 0.085));
        let muzzle = capsule(p, Vec3::new(0.0, -0.002, -0.08), Vec3::new(0.0, -0.028, -0.215), 0.043, 0.027);
        let jaw = capsule(p, Vec3::new(0.0, -0.03, -0.03), Vec3::new(0.0, -0.043, -0.19), 0.03, 0.017);
        let nape = capsule(p, Vec3::new(0.0, -0.01, 0.0), Vec3::new(0.0, -0.045, 0.045), 0.052, 0.054);
        blend(blend(blend(skull, muzzle, 0.04), jaw, 0.02), nape, 0.03).min(ear(q)).min(horn(q))
    };
    let (center, half) = if antlers { (Vec3::new(0.0, 0.17, -0.05), 0.4) } else { (Vec3::new(0.0, 0.03, -0.09), 0.2) };
    sculpt(shape, center, half, 0.0075, |p, n| {
        let q = Vec3::new(p.x.abs(), p.y, p.z);
        if (q - Vec3::new(0.047, 0.026, -0.083)).length() < 0.0145 {
            return (SOOT, Material::Metal, 0.0);
        }
        if p.z < -0.226 && p.y > -0.045 {
            return ([0.02, 0.018, 0.017], Material::Metal, 0.0);
        }
        if horn(q) < 0.002 {
            return (mix([0.24, 0.16, 0.09], [0.62, 0.52, 0.38], smoothstep(0.2, 0.5, p.y)), Material::Bark, 0.0);
        }
        if ear(q) < 0.002 {
            return soft(if n.z < -0.4 { mix(CREAM, COAT, smoothstep(0.03, 0.0, (q.y - 0.4 * q.x - 0.052).abs()) * 0.2) } else { brindle(p, COAT) });
        }
        let pale = smoothstep(-0.025, -0.045, p.y + 0.12 * (p.z + 0.2)).max(smoothstep(-0.19, -0.205, p.z));
        let blaze = smoothstep(0.02, 0.0, p.x.abs()) * smoothstep(0.3, 0.8, n.y) * 0.5;
        soft(brindle(p, mix(mix(COAT, SPINE, blaze), CREAM, pale)))
    })
}

fn deer_tail() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| ellipsoid(p, Vec3::new(0.0, -0.085, 0.0), Vec3::new(0.034, 0.1, 0.02));
    sculpt(shape, Vec3::new(0.0, -0.085, 0.0), 0.12, 0.009, |_, n| soft(if n.z > 0.35 { SPINE } else { [0.75, 0.71, 0.64] }))
}

/// Upper leg of either pair; `hind` ones carry the thigh.
fn deer_thigh(hind: bool) -> Vec<SourceSurfel> {
    let length = if hind { HINDLEG.0 } else { FORELEG.0 };
    let shape = |p: Vec3| {
        let end = Vec3::new(0.0, -length, 0.0);
        if hind {
            let ham = ellipsoid(p, Vec3::new(0.0, -0.11, -0.03), Vec3::new(0.055, 0.19, 0.115));
            blend(ham, capsule(p, Vec3::new(0.0, -0.2, -0.045), end, 0.062, 0.027), 0.06)
        } else {
            let top = ellipsoid(p, Vec3::new(0.0, -0.05, 0.0), Vec3::new(0.047, 0.13, 0.07));
            blend(top, capsule(p, Vec3::new(0.0, -0.1, 0.005), end, 0.043, 0.027), 0.04)
        }
    };
    sculpt(shape, Vec3::new(0.0, -length * 0.5, 0.0), 0.32, 0.0105, |p, n| {
        soft(brindle(p, mix(COAT, CREAM, smoothstep(0.7, 0.95, n.z) * smoothstep(-0.12, -0.25, p.y) * 0.5)))
    })
}

fn deer_shin(hind: bool) -> Vec<SourceSurfel> {
    let length = if hind { HINDLEG.1 } else { FORELEG.1 };
    let shape = |p: Vec3| {
        let joint = ellipsoid(p, Vec3::new(0.0, 0.0, if hind { 0.008 } else { -0.004 }), Vec3::new(0.027, 0.04, 0.033));
        let fetlock = Vec3::new(0.0, 0.075 - length, 0.004);
        let cannon = capsule(p, Vec3::ZERO, fetlock, 0.0235, 0.0175);
        let ankle = capsule(p, fetlock, Vec3::new(0.0, 0.04 - length, -0.012), 0.0225, 0.019);
        let t = ((p.y + length) / 0.05).clamp(0.0, 1.0);
        let toe = Vec3::new(p.x, 0.0, p.z + 0.03 - 0.014 * t);
        let hoof = (toe.length() - 0.031 + 0.009 * t).max(-length - p.y).max(p.y + length - 0.05);
        blend(blend(cannon, joint, 0.02), ankle, 0.012).min(hoof)
    };
    sculpt(shape, Vec3::new(0.0, -length * 0.5, 0.0), 0.24, 0.0075, |p, _| {
        if p.y < 0.047 - length {
            return (HOOF, Material::Solid, 0.0);
        }
        soft(brindle(p, mix(COAT, SPINE, 0.35 * smoothstep(-0.05, -0.25, p.y))))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mood {
    Graze,
    /// Head up, looking around.
    Watch,
    Walk,
    /// Running for its life, for at least this many more seconds.
    Bolt(f32),
    /// Eating from a bush, a bed or whatever `plate` is.
    Browse,
    /// Lying down.
    Rest,
}

/// A hoof on the ground, or on its way there.
#[derive(Clone, Copy, Debug, Default)]
struct Hoof {
    at: Vec3,
    from: Vec3,
    /// 1 when planted.
    t: f32,
    /// Has already stepped in this cycle.
    done: bool,
}

#[derive(Clone, Debug)]
struct Deer {
    life: Life,
    rng: Rng,
    stag: bool,
    size: f32,
    /// On the ground, below the middle of the barrel.
    at: Vec3,
    yaw: f32,
    speed: f32,
    mood: Mood,
    timer: f32,
    goal: Vec3,
    /// Heading it is steering for.
    course: f32,
    danger: Vec3,
    startled: Option<(f32, Vec3)>,
    cycle: f32,
    hooves: [Hoof; 4],
    slope: f32,
    /// 0 with the head held high, 1 at the grass.
    bow: f32,
    gaze: f32,
    flag: f32,
    lean: f32,
    fall: (f32, Vec3),
    index: usize,
    ticks: usize,
    nature: Nature,
    needs: Needs,
    /// What it does once it is there.
    then: Mood,
    plate: Option<(Plate, bool)>,
    /// The closest it came to its goal, and for how long it got no closer.
    progress: (f32, f32),
    /// 0 standing, 1 lying with its legs folded.
    couch: f32,
    /// 1 with its head laid back on its flank.
    curl: f32,
}

impl Deer {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xDEE2 ^ (index as u64) << 20);
        let size = match index {
            0 => 1.12,
            4 | 5 => rng.range(0.6, 0.68),
            _ => rng.range(0.92, 1.0),
        };
        Self {
            life: Life::Well,
            stag: index == 0,
            size,
            at: Vec3::ZERO,
            yaw: 0.0,
            speed: 0.0,
            mood: Mood::Graze,
            timer: 0.0,
            goal: Vec3::ZERO,
            course: 0.0,
            danger: Vec3::ZERO,
            startled: None,
            cycle: rng.unit(),
            hooves: [Hoof::default(); 4],
            slope: 0.0,
            bow: 0.0,
            gaze: 0.0,
            flag: 0.0,
            lean: 0.0,
            fall: (0.0, Vec3::ZERO),
            index,
            ticks: index,
            nature: Nature::born(seed ^ 0xDEE2 ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0xDEE2 ^ (index as u64) << 20),
            then: Mood::Graze,
            plate: None,
            progress: (0.0, 0.0),
            couch: 0.0,
            curl: 0.0,
            rng,
        }
    }

    fn passable(here: &Here, p: Vec3, size: f32) -> bool {
        here.standable(p, 0.45 * size + 0.1, 1.6, 120.0, 0.75) && Self::drop_at(here, p, size) < 0.62 * size
    }

    /// How far the ground falls across its stance: ledges are steps that the
    /// slope of the land does not show.
    fn drop_at(here: &Here, p: Vec3, size: f32) -> f32 {
        let reach = 0.4 * size;
        let (low, high) = [(reach, 0.0), (-reach, 0.0), (0.0, reach), (0.0, -reach)]
            .map(|(dx, dz)| here.ground(p + Vec3::new(dx, 0.0, dz)))
            .iter()
            .fold((f32::MAX, f32::MIN), |(low, high), &level| (low.min(level), high.max(level)));
        high - low
    }

    /// A free spot somewhere around `center`.
    fn spot_near(&mut self, here: &Here, center: Vec3, spread: f32) -> Option<Vec3> {
        (0..12).find_map(|_| {
            let angle = self.rng.unit() * TAU;
            let p = center + Vec3::new(angle.cos(), 0.0, angle.sin()) * (spread * self.rng.range(0.25, 1.0));
            Self::passable(here, p, self.size).then(|| Vec3::new(p.x, here.ground(p), p.z))
        })
    }

    fn put(&mut self, at: Vec3, here: &Here) {
        self.at = at;
        self.yaw = self.rng.unit() * TAU;
        (self.course, self.speed, self.startled, self.lean) = (self.yaw, 0.0, None, 0.0);
        self.mood = if self.rng.unit() < 0.7 { Mood::Graze } else { Mood::Watch };
        self.bow = f32::from(self.mood == Mood::Graze);
        self.timer = self.rng.range(2.0, 12.0);
        (self.plate, self.couch, self.curl) = (None, 0.0, 0.0);
        if here.day.abed(self.nature) {
            (self.mood, self.couch, self.curl, self.bow) = (Mood::Rest, 1.0, 1.0, 0.0);
        }
        for leg in 0..4 {
            let foot = self.home(leg, here);
            self.hooves[leg] = Hoof { at: foot, from: foot, t: 1.0, done: false };
        }
    }

    /// Where a hoof belongs while standing.
    fn home(&self, leg: usize, here: &Here) -> Vec3 {
        let rest = if leg < 2 { FOREFOOT } else { HINDFOOT };
        let side = if leg.is_multiple_of(2) { 1.0 } else { -1.0 };
        let p = self.at + rotate(attitude(self.yaw, 0.0, 0.0), Vec3::new(rest.x * side, 0.0, rest.z)) * self.size;
        Vec3::new(p.x, here.ground(p), p.z)
    }

    /// Its own place in the shade: everyone has a side to lie on.
    fn bed(&mut self, here: &Here, center: Vec3) -> Vec3 {
        let way = toward(self.index as f32 * TAU / HERD as f32, 0.0);
        let p = center + way * 2.3;
        if Self::passable(here, p, self.size) { Vec3::new(p.x, here.ground(p), p.z) } else { self.spot_near(here, center, 5.0).unwrap_or(self.at) }
    }

    /// Where to stand so that the head reaches the plant.
    fn beside(&mut self, here: &Here, plate: &Plate) -> Option<Vec3> {
        let from = yaw_of(self.at - plate.at);
        (0..9).find_map(|option| {
            let turn = [0.0, 0.5, -0.5, 1.0, -1.0, 1.7, -1.7, 2.5, 3.1][option];
            let p = plate.at + toward(from + turn, 0.0) * (plate.reach + 1.2 * self.size);
            Self::passable(here, p, self.size).then(|| Vec3::new(p.x, here.ground(p), p.z))
        })
    }

    fn set_out(&mut self, goal: Vec3, then: Mood) {
        (self.goal, self.then, self.mood) = (goal, then, Mood::Walk);
        // Long enough to get there, even around things.
        self.timer = flat(goal - self.at).length() * 1.6 + 12.0;
        self.progress = (f32::INFINITY, 0.0);
    }

    /// Settles what to do next: `center` is where the herd keeps to, and
    /// `table` what grows around it.
    fn decide(&mut self, here: &Here, center: Vec3, table: &[Plate]) {
        let abed = here.day.abed(self.nature);
        if abed || self.needs.weary(&here.day) {
            let bed = self.bed(here, center);
            if flat(bed - self.at).length() < 1.2 {
                (self.mood, self.timer) = (Mood::Rest, 20.0);
            } else {
                self.set_out(bed, Mood::Rest);
            }
            return;
        }
        if self.needs.peckish(&here.day) && !table.is_empty() {
            let favourite = self.index * 5 % table.len();
            let pick = if self.rng.unit() < 0.7 { favourite } else { self.rng.index(table.len()) };
            if let Some(goal) = self.beside(here, &table[pick]) {
                self.plate = Some((table[pick], pick == favourite));
                self.set_out(goal, Mood::Browse);
                return;
            }
        }
        let strayed = flat(center - self.at).length() > 11.0;
        let choice = self.rng.unit();
        if strayed || choice < 0.45 {
            match self.spot_near(here, center, if strayed { 6.0 } else { 9.0 }) {
                Some(goal) => self.set_out(goal, Mood::Graze),
                None => (self.mood, self.timer) = (Mood::Graze, 3.0),
            }
        } else if choice < 0.62 {
            (self.mood, self.timer) = (Mood::Watch, self.rng.range(2.0, 5.0));
        } else {
            (self.mood, self.timer) = (Mood::Graze, self.rng.range(5.0, 14.0));
        }
    }

    fn doing(&self) -> &'static str {
        match (self.mood, self.plate) {
            (Mood::Bolt(_), _) => "running for its life",
            (Mood::Watch, _) => "listening",
            (Mood::Graze, _) => "grazing",
            (Mood::Rest, _) if self.curl > 0.4 => "asleep in its own bed",
            (Mood::Rest, _) => "lying in the shade, chewing",
            (Mood::Browse, Some((plate, true))) => match plate.food {
                Food::Willow => "browsing its favourite willow",
                Food::Flowers => "eating from its favourite flower bed",
                Food::Mushrooms => "nibbling at its favourite mushrooms",
                _ => "browsing its favourite bush",
            },
            (Mood::Browse, Some((plate, false))) => match plate.food {
                Food::Willow => "browsing a willow",
                Food::Flowers => "eating flowers",
                Food::Mushrooms => "nibbling at mushrooms",
                _ => "browsing a bush",
            },
            (Mood::Browse, None) => "browsing",
            (Mood::Walk, _) => match self.then {
                Mood::Browse => "on its way to something tasty",
                Mood::Rest => "on its way to bed",
                _ => "walking with the herd",
            },
        }
    }

    fn step(&mut self, here: &Here, center: Vec3, others: &[Vec3], table: &[Plate]) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well | Life::Caught(_) => {}
            Life::Fallen(t) => {
                self.couch *= 1.0 - ease(3.0);
                self.curl *= 1.0 - ease(6.0);
                // The legs give way, and it rolls onto its side.
                self.speed *= 1.0 - ease(2.5);
                let next = self.at + toward(self.yaw, 0.0) * (self.speed * TICK);
                if Self::passable(here, next, self.size) {
                    self.at = next;
                }
                self.at.y += (here.ground(self.at) - self.at.y) * ease(12.0);
                self.fall.0 = smoothstep(0.05, 0.95, t).powf(1.4);
                self.bow += (0.0 - self.bow) * ease(4.0);
                self.flag *= 1.0 - ease(5.0);
                return dissolving;
            }
            Life::Gone(left) => {
                if left <= 0.0 && let Some(p) = self.spot_near(here, center, 70.0).filter(|p| here.unseen(*p, 140.0)) {
                    self.put(p, here);
                    (self.life, self.fall.0, self.mood) = (Life::Well, 0.0, Mood::Walk);
                    self.needs.renew();
                }
                return false;
            }
        }
        self.ticks += 1;
        self.think(here, center, others, table);
        self.walk(here);
        false
    }

    fn think(&mut self, here: &Here, center: Vec3, others: &[Vec3], table: &[Plate]) {
        self.timer -= TICK;
        let abed = here.day.abed(self.nature);
        match self.mood {
            Mood::Rest if self.couch > 0.9 => {
                if abed { self.needs.sleep(TICK) } else { self.needs.rest(TICK) }
            }
            _ => self.needs.pass(self.nature, &here.day, TICK),
        }
        let bolting = matches!(self.mood, Mood::Bolt(_));
        // They notice someone well before they run from them.
        let ear = self.nature.nerve() * (1.0 - 0.35 * self.curl);
        let noticed = here.danger(self.at, 26.0 * ear);
        if let Some(from) = here.danger(self.at, 13.0 * ear) {
            self.danger = from;
            if let Mood::Bolt(left) = &mut self.mood {
                *left = left.max(1.2);
            } else if self.startled.is_none() {
                self.startled = Some((self.rng.range(0.03, 0.35), from));
            }
        }
        if let Some((delay, from)) = &mut self.startled {
            *delay -= TICK;
            if *delay <= 0.0 {
                self.danger = *from;
                (self.mood, self.startled) = (Mood::Bolt(self.rng.range(3.5, 5.0)), None);
            }
        }
        let to_goal = flat(self.goal - self.at);
        match self.mood {
            Mood::Bolt(left) => {
                self.mood = Mood::Bolt(left - TICK);
                if left <= 0.0 {
                    (self.mood, self.timer) = (Mood::Watch, self.rng.range(3.0, 7.0));
                }
            }
            Mood::Walk if to_goal.length() < 0.35 || self.timer <= 0.0 || self.progress.1 > 7.0 => {
                let there = to_goal.length() < 1.5;
                self.mood = if there { self.then } else { Mood::Graze };
                self.timer = if self.mood == Mood::Graze { self.rng.range(6.0, 16.0) } else { 25.0 };
            }
            Mood::Browse => {
                if self.needs.eat(TICK / 14.0) || self.timer <= 0.0 {
                    (self.mood, self.timer) = (Mood::Watch, self.rng.range(1.5, 4.0));
                }
            }
            Mood::Rest => {
                // Up again when rested, or in the morning.
                if self.timer <= 0.0 && !abed && self.needs.tired <= 0.05 {
                    (self.mood, self.timer) = (Mood::Watch, self.rng.range(2.0, 6.0));
                }
            }
            Mood::Walk => {
                let left = to_goal.length();
                self.progress = if left < self.progress.0 - 0.4 { (left, 0.0) } else { (self.progress.0, self.progress.1 + TICK) };
            }
            Mood::Graze | Mood::Watch if self.timer <= 0.0 => self.decide(here, center, table),
            Mood::Graze => {
                // Grass fills it only where there is nothing better.
                self.needs.eat(TICK / if table.is_empty() { 55.0 } else { 500.0 });
            }
            _ => {}
        }
        if noticed.is_some() && matches!(self.mood, Mood::Graze | Mood::Walk | Mood::Browse) {
            (self.mood, self.timer) = (Mood::Watch, 2.5);
        }
        // Steering looks a little farther every few ticks.
        let desired = match self.mood {
            Mood::Bolt(_) => flat(self.at - self.danger).normalized_or(toward(self.yaw, 0.0)),
            _ => to_goal.normalized_or(toward(self.yaw, 0.0)),
        };
        let crowd = others.iter().enumerate().filter(|(index, _)| *index != self.index).fold(Vec3::ZERO, |sum, (_, other)| {
            let gap = flat(self.at - *other);
            let near = gap.length().max(0.2);
            sum + gap / near * ((2.4 - near) / 1.6).clamp(0.0, 1.0)
        });
        let on_the_move = bolting || self.mood == Mood::Walk;
        if on_the_move && self.ticks.is_multiple_of(if bolting { 5 } else { 9 }) {
            let wish = (desired + crowd * 0.7).normalized_or(desired);
            let probes: &[f32] = if bolting { &[1.3, 2.8, 5.0, 8.0, 12.0] } else { &[0.9, 1.8, 3.2] };
            let mut best = (f32::NEG_INFINITY, self.course);
            for option in 0..13 {
                let turn = [0.0, 0.25, -0.25, 0.5, -0.5, 0.8, -0.8, 1.15, -1.15, 1.6, -1.6, 2.2, -2.2][option];
                let heading = yaw_of(wish) + turn;
                let way = toward(heading, 0.0);
                let clear = probes.iter().take_while(|reach| Self::passable(here, self.at + way * **reach, self.size)).count();
                let sharp = turn_between(self.yaw, heading).abs();
                let score = clear as f32 * 1.6 - turn.abs() * 0.9 - sharp * if bolting { 0.35 } else { 0.1 };
                if score > best.0 {
                    best = (score, heading);
                }
                if turn == 0.0 && clear == probes.len() {
                    break;
                }
            }
            self.course = best.1;
        }
        let aim = match self.mood {
            Mood::Bolt(_) => 10.0 * (0.75 + 0.25 * self.size),
            // Quicker when it has far to go.
            Mood::Walk => 0.95 + 0.65 * smoothstep(6.0, 14.0, to_goal.length()),
            _ => 0.0,
        };
        let off = turn_between(self.yaw, self.course);
        // It turns before it goes, but never spins on the spot.
        let pace = aim * if bolting { 1.0 - 0.5 * smoothstep(0.8, 2.4, off.abs()) } else { smoothstep(1.4, 0.4, off.abs()) * 0.75 + 0.25 };
        // It has to get up first.
        let pace = pace * smoothstep(0.35, 0.0, self.couch);
        self.speed += (pace - self.speed) * ease(if bolting { 3.2 } else { 2.2 });
        let lying = self.mood == Mood::Rest && self.speed < 0.05;
        self.couch += (f32::from(lying) - self.couch) * ease(if bolting { 9.0 } else { 1.6 });
        let asleep = lying && abed && self.couch > 0.8 && noticed.is_none();
        self.curl += (f32::from(asleep) - self.curl) * ease(if bolting { 10.0 } else { 1.0 });
        if on_the_move {
            let rate = if bolting { 4.2 } else { 1.3 };
            let turned = (off * ease(5.0)).clamp(-rate * TICK, rate * TICK);
            self.yaw = (self.yaw + turned).rem_euclid(TAU);
            let tilt = (turned / TICK * self.speed / GRAVITY * 0.5).clamp(-0.32, 0.32);
            self.lean += (tilt - self.lean) * ease(6.0);
        } else {
            self.lean *= 1.0 - ease(6.0);
            if let (Mood::Browse, Some((plate, _))) = (self.mood, self.plate) {
                let turn = turn_between(self.yaw, yaw_of(plate.at - self.at));
                self.yaw = (self.yaw + (turn * ease(3.0)).clamp(-0.9 * TICK, 0.9 * TICK)).rem_euclid(TAU);
                self.course = self.yaw;
            }
        }
        // How deep the head goes for each kind of food.
        let deep = match (self.mood, self.plate) {
            (Mood::Graze, _) => 1.0,
            (Mood::Browse, Some((plate, _))) => match plate.food {
                Food::Willow => 0.12,
                Food::Bush => 0.42,
                Food::Flowers => 0.66,
                _ => 1.0,
            },
            (Mood::Rest, _) => 0.18,
            _ => 0.0,
        };
        let grazing = self.mood == Mood::Graze;
        self.bow += (deep - self.bow) * ease(if bolting { 8.0 } else { 2.2 });
        let watched = noticed.unwrap_or(self.at + toward(self.yaw + 1.1 * (here.time * 0.35 + self.index as f32 * 2.0).sin(), 0.0));
        let glance = if self.mood == Mood::Watch || self.mood == Mood::Rest { turn_between(self.yaw, yaw_of(watched - self.at)).clamp(-1.3, 1.3) } else { 0.0 };
        let sway = if grazing { 0.35 * (here.time * 0.4 + self.index as f32).sin() } else { 0.0 };
        self.gaze += (glance + sway - self.gaze) * ease(3.0);
        self.flag += (f32::from(bolting) - self.flag) * ease(6.0);
    }

    fn walk(&mut self, here: &Here) {
        let next = self.at + toward(self.yaw, 0.0) * (self.speed * TICK);
        // Whoever is stuck may go anywhere but down a steeper drop.
        let freed = || {
            !Self::passable(here, self.at, self.size)
                && Self::drop_at(here, next, self.size) <= Self::drop_at(here, self.at, self.size).max(0.62 * self.size)
        };
        if Self::passable(here, next, self.size) || freed() {
            (self.at.x, self.at.z) = (next.x, next.z);
        } else {
            self.speed *= 0.8;
            self.course += 0.9 * TICK * 5.0;
            self.yaw += 2.0 * TICK;
        }
        // Never into a trunk, whatever it was thinking.
        let middle = self.at + UP * (BARREL * self.size);
        if let Some(contact) = here.colliders.touch(middle, 0.3 * self.size) {
            // Nor over an edge because of it.
            let aside = self.at + flat(contact.normal) * contact.depth.min(2.5 * TICK);
            if Self::drop_at(here, aside, self.size) <= Self::drop_at(here, self.at, self.size).max(0.62 * self.size) {
                self.at = aside;
            }
        }
        let ahead = toward(self.yaw, 0.0) * (0.33 * self.size);
        let (front, back) = (here.ground(self.at + ahead), here.ground(self.at - ahead));
        self.at.y += ((front + back) * 0.5 - self.at.y) * ease(14.0 + 2.0 * self.speed);
        self.slope += ((front - back).atan2(0.66 * self.size) - self.slope) * ease(8.0);
        let run = smoothstep(1.5, 6.0, self.speed);
        let beat = (0.35 + 0.85 * self.speed / self.size).min(1.15) * (1.0 - run) + 2.35 * run;
        self.cycle = (self.cycle + beat * TICK * smoothstep(0.0, 0.15, self.speed)).fract();
        let duty = 0.64 - 0.34 * run;
        let velocity = toward(self.yaw, 0.0) * self.speed;
        let steady = self.speed < 0.12;
        for leg in 0..4 {
            let offset = if run > 0.5 { [0.5, 0.59, 0.0, 0.08] } else { [0.25, 0.75, 0.0, 0.5] }[leg];
            let phase = (self.cycle + offset).fract();
            let home = self.home(leg, here);
            let swing = if steady { 0.32 } else { (1.0 - duty) / beat.max(0.4) };
            let alone = self.hooves.iter().all(|hoof| hoof.t >= 1.0);
            let hoof = &mut self.hooves[leg];
            if phase < duty {
                hoof.done = false;
            }
            let due = if steady { alone && (home - hoof.at).length() > 0.1 * self.size } else { phase >= duty && !hoof.done };
            if hoof.t >= 1.0 && due {
                (hoof.from, hoof.t, hoof.done) = (hoof.at, 0.0, true);
            }
            if hoof.t < 1.0 {
                hoof.t = (hoof.t + TICK / swing).min(1.0);
                let left = (1.0 - hoof.t) * swing;
                let stance = if steady { 0.0 } else { duty / beat.max(0.4) };
                let land = home + velocity * (left + stance * 0.5);
                let land = Vec3::new(land.x, here.ground(land), land.z);
                let eased = smoothstep(0.0, 1.0, hoof.t);
                let high = (0.09 + 0.16 * run) * self.size;
                hoof.at = hoof.from.lerp(land, eased) + UP * (high * (hoof.t * PI).sin());
                hoof.at.y = hoof.at.y.max(here.ground(hoof.at));
            }
        }
    }

    fn body(&self) -> Frame {
        let run = smoothstep(1.5, 6.0, self.speed);
        let fall = self.fall.0;
        let size = self.size;
        // One long leap per stride: off the hind legs, down on the fore.
        let leap = run * (1.0 - fall);
        let phase = self.cycle * TAU;
        let bob = leap * 0.13 * (phase - 2.2).cos() + (1.0 - run) * 0.012 * (phase * 2.0).sin() * smoothstep(0.1, 0.6, self.speed);
        let rock = leap * 0.17 * (phase - 0.6).cos();
        // Grazing lowers the shoulders a little.
        let stand = (BARREL + 0.018) * (1.0 - self.couch) + 0.17 * self.couch;
        let height = (stand * (1.0 - fall) + 0.15 * fall + bob) * size;
        let up = Vec3::new(0.0, 1.0, 0.0);
        Frame {
            at: self.at + up * height,
            turn: attitude(self.yaw, self.slope + rock - 0.09 * self.bow * (1.0 - fall) * (1.0 - self.couch), self.lean * (1.0 - fall) + 1.42 * fall * self.fall.1.x),
            scale: size,
        }
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>) {
        let fall = self.fall.0;
        let mut body = self.body();
        let vanish = self.life.size();
        let start = out.len();
        out.push(body.part(roots[0], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
        let run = smoothstep(1.5, 6.0, self.speed);
        // The neck: up and forwards, stretched when running, down to graze.
        let side = self.gaze.sin();
        let nod = 0.05 * (self.cycle * TAU * 2.0).sin() * smoothstep(0.1, 0.6, self.speed);
        let high = Vec3::new(side * 0.28, 0.86 + nod, -0.52);
        let low = Vec3::new(side * 0.35, -0.86, -0.44);
        let ran = Vec3::new(side * 0.2, 0.62 + nod, -0.8);
        let limp = Vec3::new(0.0, 0.05, -1.0);
        // Chewing, the head goes up and down a little.
        let chew = if matches!(self.mood, Mood::Browse | Mood::Rest) { 0.04 * (self.needs.hunger * if self.mood == Mood::Browse { 70.0 } else { 2500.0 }).sin() } else { 0.0 };
        let back = Vec3::new(0.74, -0.12, 0.5);
        let along = high.lerp(ran, run).lerp(low, self.bow + chew).lerp(limp, fall);
        // Asleep, the neck lies around to the flank, by way of the side.
        let round = Vec3::new(0.95, 0.35, -0.3);
        let along = along.lerp(round, (self.curl * 2.0).min(1.0)).lerp(back, (self.curl * 2.0 - 1.0).max(0.0)).normalized_or(UP);
        let poll = THROAT + along * NECK;
        out.push(body.part(roots[1], THROAT, hang(THROAT, poll, Vec3::new(0.0, -0.6, -1.0).lerp(Vec3::new(0.0, -1.0, 0.6), self.bow))));
        let tilt = -0.18 - 0.95 * self.bow.max(0.0) - 0.25 * fall - 0.1 * self.curl;
        let head = compose(quaternion(UP, -self.gaze * 0.75 * (1.0 - fall) * (1.0 - self.curl) - 2.5 * self.curl), quaternion(RIGHT, tilt));
        out.push(body.part(roots[if self.stag { 3 } else { 2 }], poll, head));
        let wag = 0.12 * (self.cycle * TAU).sin() * run;
        out.push(body.part(roots[4], Vec3::new(0.0, 0.105, 0.485), quaternion(RIGHT, -0.22 - 2.0 * self.flag + wag)));
        for leg in 0..4 {
            let (root, rest, lengths, parts) = if leg < 2 {
                (ELBOW, FOREFOOT, FORELEG, [roots[5], roots[6]])
            } else {
                (HIP, HINDFOOT, HINDLEG, [roots[7], roots[8]])
            };
            let mirror = |v: Vec3| Vec3::new(if leg % 2 == 0 { v.x } else { -v.x }, v.y, v.z);
            let joint = body.point(mirror(root));
            // Lying down, the legs stay straight out from the body.
            let slack = body.point(mirror(Vec3::new(rest.x * 0.6, -0.7, rest.z * if leg < 2 { 1.45 } else { 1.3 })));
            // On steep ground a hoof may be out of reach: it lifts off early.
            let mut hoof = self.hooves[leg].at - joint;
            let aside = flat(hoof).length();
            hoof = flat(hoof) * (0.62 * self.size / aside.max(1.0e-3)).min(1.0) + UP * hoof.y.min(-0.32 * self.size);
            // Lying, the hooves are drawn up under the body.
            let tucked = body.point(mirror(if leg < 2 { Vec3::new(0.15, -0.135, -0.27) } else { Vec3::new(0.195, -0.13, 0.236) }));
            let wanted = (joint + hoof).lerp(tucked, self.couch).lerp(slack, smoothstep(0.0, 0.6, fall));
            // Knees bend forwards and hocks backwards, wherever the leg points.
            // The hinge ignores the lean: lined up with the leg, it would flip.
            let level = attitude(self.yaw, 0.0, 1.42 * fall * self.fall.1.x);
            let hinge = rotate(level, if leg < 2 { RIGHT } else { -RIGHT });
            let (knee, foot) = reach(joint, wanted, lengths.0 * self.size, lengths.1 * self.size, {
                // Folded, every joint points forwards along the ground, with
                // the hoof back beside where the leg begins.
                let bend = hinge.cross(wanted - joint).normalized_or(UP);
                let out = rotate(level, mirror(RIGHT));
                let forward = rotate(level, mirror(Vec3::new(0.15, if leg < 2 { -0.02 } else { -0.15 }, -1.0)));
                bend.lerp(out, (self.couch * 2.0).min(1.0)).lerp(forward, (self.couch * 2.0 - 1.0).max(0.0))
            });
            let front = rotate(body.turn, -BACK);
            out.push(moving(parts[0], joint, hang(joint, knee, front), self.size));
            out.push(moving(parts[1], knee, hang(knee, foot, front), self.size));
        }
        // Dissolving, everything draws together towards the middle.
        body.at.y -= 0.1 * self.size;
        for part in &mut out[start..] {
            if vanish <= 0.0 {
                part.flags |= Instance::HIDDEN;
            } else if vanish < 1.0 {
                let p = body.at.lerp(Vec3::new(part.position[0], part.position[1], part.position[2]), vanish);
                (part.position, part.scale) = ([p.x, p.y, p.z], part.scale * vanish);
            }
        }
    }

    fn touched(&self, blow: &Blow) -> bool {
        let body = self.body();
        let along = Vec3::new(0.0, 0.86, -0.52).lerp(Vec3::new(0.0, -0.86, -0.44), self.bow).normalized_or(UP);
        [
            (Vec3::new(0.0, -0.02, -0.28), 0.17), (Vec3::new(0.0, 0.0, 0.0), 0.15), (Vec3::new(0.0, 0.02, 0.3), 0.16),
            (THROAT + along * (NECK * 0.5), 0.09), (THROAT + along * NECK - BACK * 0.08, 0.09),
        ]
        .into_iter()
        .any(|(local, radius)| cut_by(blow, body.point(local), radius * self.size))
            || self.hooves.iter().enumerate().any(|(leg, hoof)| {
                let root = if leg < 2 { ELBOW } else { HIP };
                let joint = body.point(Vec3::new(if leg % 2 == 0 { root.x } else { -root.x }, root.y, root.z));
                [0.4, 0.7].into_iter().any(|t| cut_by(blow, joint.lerp(hoof.at, t), 0.05 * self.size))
            })
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        // It falls the way the blade was going.
        let right = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        self.fall = (0.0, Vec3::new(if blow.motion().dot(right) >= 0.0 { 1.0 } else { -1.0 }, 0.0, 0.0));
    }
}

// --------------------------------------------------------------- butterflies

const BUTTERFLIES: usize = 14;
const BUTTERFLY_PARTS: usize = 2;
const BUTTERFLY_KINDS: usize = 4;

/// One wing pair with half of the body, reaching along +x in the plane y = 0.
/// The two halves turn around the z axis.
fn butterfly_half(kind: usize, side: f32) -> Vec<SourceSurfel> {
    // Outline of the forewing and the hindwing: radius for an angle around the
    // hinge, 0 along +x and growing towards the tail.
    let outline = |angle: f32| {
        let fore = if (-1.25..0.32).contains(&angle) { 0.05 * (1.0 - ((angle + 0.62) / 0.95).powi(4)).max(0.0).powf(0.4) } else { 0.0 };
        let hind = if (0.12..1.42).contains(&angle) { 0.038 * (1.0 - ((angle - 0.8) / 0.68).powi(4)).max(0.0).powf(0.45) } else { 0.0 };
        fore.max(hind)
    };
    let mut surfels = Vec::new();
    let spacing = 0.0017;
    for index in 0..64 * 64 {
        let (x, z) = ((index % 64) as f32 * spacing, ((index / 64) as f32 - 30.0) * spacing);
        let (r, angle) = ((x * x + z * z).sqrt(), z.atan2(x.max(1.0e-5)));
        let rim = outline(angle);
        if r > rim || rim <= 0.0 {
            continue;
        }
        let edge = r / rim;
        let vein = ((angle * 9.0).sin().abs() < 0.16 && edge > 0.3) || edge > 0.86;
        let dots = edge > 0.88 && (angle * 21.0).sin() > 0.5;
        let color = match kind {
            // Orange with black veins and white dots in the border.
            0 => if dots { WHITE } else if vein { SOOT } else { mix([0.6, 0.17, 0.03], [0.66, 0.28, 0.05], edge) },
            1 => if angle < -0.55 && edge > 0.8 || (x - 0.026).hypot(z + 0.012) < 0.0035 { SOOT } else { [0.84, 0.84, 0.76] },
            2 => if edge > 0.93 { WHITE } else if edge > 0.86 { SOOT } else { mix([0.16, 0.28, 0.58], [0.09, 0.16, 0.42], edge) },
            _ => if (x - 0.022).hypot(z - 0.014) < 0.003 { [0.8, 0.25, 0.02] } else { mix([0.66, 0.6, 0.16], [0.58, 0.57, 0.24], edge) },
        };
        let p = Vec3::new(x * side, 0.0, z);
        surfels.push(SourceSurfel { closed: false, ..SourceSurfel::disc(p, UP, spacing * 0.8, color, Material::Silk) });
    }
    let body = |p: Vec3| {
        let trunk = capsule(p, Vec3::new(0.0, 0.0, -0.011), Vec3::new(0.0, -0.001, 0.021), 0.0034, 0.0016);
        let feeler = capsule(Vec3::new(p.x.abs(), p.y, p.z), Vec3::new(0.001, 0.001, -0.013), Vec3::new(0.009, 0.006, -0.027), 0.0005, 0.0009);
        trunk.min(feeler)
    };
    surfels.extend(sculpt(body, Vec3::ZERO, 0.03, 0.0012, |_, _| (mix(SOOT, [0.1, 0.08, 0.06], 0.6), Material::Solid, 0.0)));
    surfels
}

#[derive(Clone, Debug)]
struct Butterfly {
    life: Life,
    rng: Rng,
    kind: usize,
    size: f32,
    home: Option<usize>,
    at: Vec3,
    velocity: Vec3,
    yaw: f32,
    beat: f32,
    /// How far the wings are spread: 0 shut above the back, 1 flat.
    open: f32,
    goal: Vec3,
    settled: bool,
    timer: f32,
    roll: f32,
    nature: Nature,
    needs: Needs,
    /// The flower it comes back to.
    favourite: Vec3,
    /// Taking a rest in the sun.
    basking: bool,
}

impl Butterfly {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xB0F1 ^ (index as u64) << 20);
        Self {
            life: Life::Well,
            kind: index % BUTTERFLY_KINDS,
            size: rng.range(1.0, 1.35),
            home: None,
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            yaw: rng.unit() * TAU,
            beat: rng.unit() * TAU,
            open: 0.5,
            goal: Vec3::ZERO,
            settled: false,
            timer: 0.0,
            roll: 0.0,
            nature: Nature::born(seed ^ 0xB0F1 ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0xB0F1 ^ (index as u64) << 20),
            favourite: Vec3::ZERO,
            basking: false,
            rng,
        }
    }

    /// A flower of the bed it lives on, or a blade of the meadow.
    fn flower(&mut self, here: &Here, home: usize) -> Vec3 {
        let (center, turn) = here.sites.blooms[home];
        match turn {
            Some(turn) => center + rotate(turn, Vec3::new(self.rng.signed() * 0.85, 0.5, self.rng.signed() * 0.3)),
            None => {
                let p = center + Vec3::new(self.rng.signed(), 0.0, self.rng.signed()) * 5.0;
                Vec3::new(p.x, here.ground(p) + 0.36, p.z)
            }
        }
    }

    fn place(&mut self, here: &Here, home: usize) {
        self.home = Some(home);
        self.favourite = self.flower(here, home);
        self.goal = self.flower(here, home);
        self.at = self.goal;
        (self.velocity, self.settled) = (Vec3::ZERO, true);
        self.timer = self.rng.range(0.0, 5.0);
    }

    fn step(&mut self, here: &Here) -> bool {
        let Some(home) = self.home else { return false };
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well | Life::Caught(_) => {}
            Life::Fallen(_) => {
                // Flutters down like a leaf.
                self.velocity.y = (self.velocity.y - 4.0 * TICK).max(-1.1);
                self.velocity = Vec3::new(self.velocity.x * 0.98, self.velocity.y, self.velocity.z * 0.98);
                let floor = here.surface(self.at) + 0.02;
                if self.at.y > floor {
                    self.at = self.at + self.velocity * TICK;
                    self.yaw += 3.0 * TICK;
                }
                self.open += (0.9 - self.open) * ease(4.0);
                return dissolving;
            }
            Life::Gone(left) => {
                if left <= 0.0 && here.unseen(here.sites.blooms[home].0, 45.0) {
                    self.life = Life::Well;
                    self.needs.renew();
                    self.place(here, home);
                }
                return false;
            }
        }
        let asleep = here.day.abed(self.nature) || here.day.winter;
        // Too much wind for it, or too dark: it holds on where it is.
        self.basking = self.needs.weary(&here.day) || self.basking && self.needs.tired > 0.1;
        let still = asleep || here.day.foul || self.basking;
        self.timer -= TICK;
        let fright = here.danger(self.at, 1.7 * self.nature.nerve());
        if self.settled {
            // Basking: the wings open and close slowly; at night they stay shut.
            let slow = 0.5 + 0.5 * (here.time * 1.1 + self.size * 40.0).sin();
            let wanted = if asleep { 0.03 } else { 0.1 + 0.8 * slow * slow };
            if asleep {
                self.needs.sleep(TICK);
            } else if still {
                self.needs.rest(TICK);
            } else {
                self.needs.pass(self.nature, &here.day, TICK);
                self.needs.eat(TICK / 22.0);
            }
            self.open += (wanted - self.open) * ease(5.0);
            self.roll *= 1.0 - ease(6.0);
            if fright.is_some() || self.timer <= 0.0 && !still {
                self.settled = false;
                self.goal = if self.rng.unit() < 0.3 { self.favourite } else { self.flower(here, home) };
                // Straight to the next flower when hungry, else a round first.
                let hungry = self.needs.hunger > 0.3;
                self.timer = if hungry { self.rng.range(1.0, 3.0) } else { self.rng.range(4.0, 14.0) };
                self.velocity = UP * 0.6;
            }
            return false;
        }
        self.needs.pass(self.nature, &here.day, TICK);
        let to = self.goal - self.at;
        let distance = to.length();
        if distance < 0.03 && fright.is_none() {
            (self.at, self.settled, self.velocity) = (self.goal, true, Vec3::ZERO);
            self.timer = self.rng.range(2.0, 9.0);
            return false;
        }
        if distance < 0.8 && self.timer > 0.0 && !still {
            self.goal = self.flower(here, home);
        }
        // Never a straight line: every beat throws it somewhere else.
        let t = here.time * 2.3 + self.size * 90.0;
        let mut toss = Vec3::new((t * 1.7).sin() + (t * 2.9).cos(), 0.9 * (t * 2.3).sin(), (t * 2.1).cos() + (t * 3.7).sin());
        let landing = self.timer <= 0.0 || still;
        let calm = if landing { smoothstep(0.0, 1.6, distance) } else { 1.0 };
        toss = toss * (0.75 * calm);
        let height = if landing { 0.0 } else { 0.5 + 0.35 * (t * 0.4).sin() };
        let aim = to + UP * height;
        let mut wanted = aim.normalized_or(UP) * (1.25 * (distance * 2.5).min(1.0)) + toss;
        if let Some(from) = fright {
            wanted = (self.at - from).normalized_or(UP) * 2.6 + UP * 1.2 + toss;
        }
        self.velocity = self.velocity + (wanted - self.velocity) * ease(5.0);
        self.at = self.at + self.velocity * TICK;
        let lowest = here.surface(self.at) + 0.15;
        self.at.y += (lowest - self.at.y).clamp(0.0, 2.0 * TICK);
        let speed = flat(self.velocity).length();
        let turned = turn_between(self.yaw, yaw_of(self.velocity)) * smoothstep(0.05, 0.5, speed) * ease(7.0);
        self.yaw = (self.yaw + turned).rem_euclid(TAU);
        self.roll += ((turned / TICK * 0.16).clamp(-0.7, 0.7) - self.roll) * ease(6.0);
        self.beat += TICK * TAU * (6.5 + 1.5 * (t * 0.9).sin());
        self.open = 0.52 + 0.5 * self.beat.sin();
        false
    }

    fn doing(&self, day: &Day) -> &'static str {
        match self.settled {
            true if day.abed(self.nature) => "asleep with its wings shut",
            true if day.foul => "sitting out the weather",
            true if self.basking => "basking",
            true if (self.goal - self.favourite).length() < 0.05 => "drinking from its favourite flower",
            true => "drinking from a flower",
            false if self.timer > 3.0 => "fluttering about",
            false => "on its way to the next flower",
        }
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>, absent: bool) {
        let size = self.size * self.life.size();
        let bob = if self.settled { 0.0 } else { -0.012 * self.beat.sin() };
        let body = Frame { at: self.at + UP * bob, turn: attitude(self.yaw, if self.settled { 0.1 } else { 0.3 }, self.roll), scale: size };
        // From nearly shut, straight up, to a little below level.
        let raised = 1.5 - 1.75 * self.open;
        for (index, side) in [(0, 1.0f32), (1, -1.0)] {
            let mut half = body.part(roots[self.kind * 2 + index], Vec3::ZERO, quaternion(BACK, side * raised));
            if size <= 0.0 || absent || self.home.is_none() {
                half.flags |= Instance::HIDDEN;
            }
            out.push(half);
        }
    }

    fn touched(&self, blow: &Blow) -> bool {
        self.home.is_some() && cut_by(blow, self.at, 0.05 * self.size)
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        self.settled = false;
        self.velocity = blow.motion() * 0.8;
    }
}

// ---------------------------------------------------------------------- fish

const FISH: usize = 36;
const FISH_LENGTH: f32 = 0.165;
const FISH_SCALE: f32 = FISH_LENGTH / 0.12;

/// Hangs along -y from its nose with its back towards +z, so that the cloth
/// bend sweeps the tail from side to side.
fn fish() -> Vec<SourceSurfel> {
    let shape = |p: Vec3| {
        let s = -p.y;
        // Deepest a third of the way back, drawn out to a narrow wrist.
        let trunk = ellipsoid(p, Vec3::new(0.0, -0.058, 0.0), Vec3::new(0.0125, 0.059, 0.0305));
        let stem = capsule(p, Vec3::new(0.0, -0.075, 0.0), Vec3::new(0.0, -0.13, 0.0), 0.0105, 0.004);
        let spread = ((s - 0.122) / 0.04).clamp(0.0, 1.0);
        let fork = s - FISH_LENGTH + 0.03 * (1.0 - (p.z.abs() / 0.031).min(1.0));
        let tail = (p.z.abs() - 0.005 - 0.03 * spread).max(fork).max(0.122 - s).max(p.x.abs() - 0.0018);
        let ridge = (p.z - 0.044 + 0.42 * (s - 0.045)).max(0.014 - p.z).max(0.043 - s).max(s - 0.09).max(p.x.abs() - 0.0016);
        let vent = (-p.z - 0.036 + 0.5 * (s - 0.082)).max(0.01 + p.z).max(0.08 - s).max(s - 0.108).max(p.x.abs() - 0.0016);
        blend(trunk, stem, 0.02).min(tail).min(ridge).min(vent)
    };
    let surfels = sculpt(shape, Vec3::new(0.0, -0.083, 0.0), 0.09, 0.0033, |p, n| {
        let eye = Vec3::new(p.x.abs() - 0.0078, p.y + 0.0165, p.z - 0.005).length();
        if eye < 0.0048 {
            return (SOOT, Material::Metal, 0.0);
        }
        if p.x.abs() < 0.003 && (p.z.abs() > 0.031 || p.y < -0.124) {
            return ([0.13, 0.15, 0.14], Material::Solid, 0.0);
        }
        // Dark from above, bright from the side, pale from below.
        let scales = 0.9 + 0.1 * (p.y * 900.0).sin() * (p.z * 900.0).sin();
        let gill = ((p.y + 0.036).abs() < 0.0016 && p.z.abs() < 0.016) as u32 as f32;
        let back = smoothstep(-0.006, 0.01, p.z + 0.002 * (p.y * 260.0).sin());
        let silver = mix([0.36, 0.39, 0.39], [0.14, 0.16, 0.16], gill);
        let color = mix(silver, [0.035, 0.052, 0.05], back).map(|c| c * scales);
        // Only the lower flank is bright enough to flash when a fish leans.
        (color, if n.x.abs() > 0.8 && p.z < -0.004 { Material::Metal } else { Material::Solid }, 0.0)
    });
    shrunk(surfels, FISH_SCALE)
}

#[derive(Clone, Debug)]
struct Fish {
    life: Life,
    rng: Rng,
    size: f32,
    at: Vec3,
    velocity: Vec3,
    facing: Vec3,
    /// Place in the shoal.
    station: Vec3,
    /// Leans into turns, which shows its silver side.
    roll: f32,
    beat: f32,
    scare: (f32, Vec3),
    nature: Nature,
    needs: Needs,
    /// Seconds of nosing about at the bottom left.
    feeding: f32,
}

/// The shoal as a whole: a point that wanders through the shallows.
#[derive(Clone, Copy, Debug, Default)]
struct Shoal {
    at: Vec3,
    yaw: f32,
    speed: f32,
}

impl Shoal {
    fn deep_enough(here: &Here, p: Vec3) -> bool {
        (-3.4..(here.day.sea - 0.7).min(-0.75)).contains(&here.terrain.height(p.x, p.z))
    }

    /// Fish keep to one hour, being all of one mind.
    fn asleep(day: &Day) -> bool {
        !(5.6..18.7).contains(&day.hour)
    }

    fn step(&mut self, here: &Here, home: usize) {
        let middle = here.sites.shallows[home];
        let t = here.time;
        let mut wish = toward(self.yaw + 0.9 * (t * 0.23).sin() + 0.7 * (t * 0.61 + 1.0).sin(), 0.0);
        let strayed = flat(middle - self.at);
        wish = wish + strayed.normalized_or(Vec3::ZERO) * smoothstep(5.0, 13.0, strayed.length()) * 1.5;
        // Shy away from the beach, and from water too deep to be seen in.
        for turn in [0.0f32, 0.7, -0.7] {
            let way = toward(self.yaw + turn, 0.0);
            if !Self::deep_enough(here, self.at + way * 3.0) {
                wish = wish - way * 1.2;
            }
        }
        if let Some(from) = here.danger(self.at, 5.5) {
            wish = wish + flat(self.at - from).normalized_or(wish) * 2.5;
        }
        let turned = turn_between(self.yaw, yaw_of(wish)).clamp(-1.0, 1.0) * ease(2.2);
        self.yaw = (self.yaw + turned).rem_euclid(TAU);
        // At night it hangs almost still above the bed; at noon it idles.
        let night = Self::asleep(&here.day);
        let pace = if night { 0.12 } else if here.day.noon() { 0.5 } else { 1.0 };
        self.speed += ((0.55 + 0.3 * (t * 0.17).sin()) * pace - self.speed) * ease(1.0);
        let next = self.at + toward(self.yaw, 0.0) * (self.speed * TICK);
        if Self::deep_enough(here, next) || !Self::deep_enough(here, self.at) {
            self.at = next;
        }
        let bed = here.terrain.height(self.at.x, self.at.z);
        let depth = if night { 0.8 } else { 0.45 };
        self.at.y += (bed + (here.day.sea - bed) * (1.0 - depth) - self.at.y) * ease(1.5);
    }
}

impl Fish {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xF154 ^ (index as u64) << 20);
        let d = rng.direction() * rng.unit().powf(0.45);
        Self {
            life: Life::Well,
            size: rng.range(0.85, 1.3),
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            facing: -BACK,
            station: Vec3::new(d.x * 0.85, d.y * 0.3, d.z * 1.45),
            roll: 0.0,
            beat: rng.unit() * TAU,
            scare: (0.0, Vec3::ZERO),
            nature: Nature::born(seed ^ 0xF154 ^ (index as u64) << 20),
            needs: Needs::born(seed ^ 0xF154 ^ (index as u64) << 20),
            feeding: 0.0,
            rng,
        }
    }

    fn station(&self, here: &Here, shoal: &Shoal) -> Vec3 {
        // Places in the shoal keep shifting a little.
        let t = here.time * 0.5 + self.size * 60.0;
        let loose = Vec3::new(t.sin(), 0.3 * (t * 1.3).sin(), (t * 0.8).cos()) * 0.16;
        shoal.at + rotate(attitude(shoal.yaw, 0.0, 0.0), self.station + loose)
    }

    fn place(&mut self, here: &Here, shoal: &Shoal) {
        self.at = self.station(here, shoal);
        self.keep_under(here);
        self.facing = toward(shoal.yaw, 0.0);
        self.velocity = self.facing * shoal.speed;
        self.scare.0 = 0.0;
    }

    /// The height it may swim at here that is closest to where it is.
    fn level(&self, here: &Here) -> f32 {
        let sea = here.day.sea;
        self.at.y.min(sea - 0.24).max((here.ground(self.at) + 0.1).min(sea - 0.1))
    }

    fn keep_under(&mut self, here: &Here) {
        self.at.y = self.level(here);
    }

    fn doing(&self, day: &Day) -> &'static str {
        match self.life {
            Life::Caught(_) => "in the beak of a gull",
            _ if self.scare.0 > 0.0 => "darting away",
            _ if Shoal::asleep(day) => "asleep above the sea bed",
            _ if self.feeding > 0.0 => "nibbling weed off the sea bed",
            _ if day.noon() => "idling in the shallows",
            _ => "swimming with its shoal",
        }
    }

    fn step(&mut self, here: &Here, shoal: &Shoal, hawks: &[Vec3]) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well => {}
            // Whoever holds it moves it.
            Life::Caught(_) => {
                self.beat += TICK * 24.0;
                return false;
            }
            Life::Fallen(_) => {
                // Drifts up, belly to the side.
                if self.at.y > here.surface(self.at) + 0.03 {
                    // Dropped by a gull.
                    drop_dead(&mut self.at, &mut self.velocity, 0.03, here.terrain);
                    return dissolving;
                }
                self.velocity = self.velocity * (1.0 - 2.0 * TICK);
                self.at = self.at + self.velocity * TICK;
                self.at.y += (here.day.sea - 0.05 - self.at.y).clamp(-0.4 * TICK, 0.4 * TICK);
                return dissolving;
            }
            Life::Gone(left) => {
                // Nobody can see far under water.
                if left <= 0.0 && here.unseen(self.station(here, shoal), 22.0) {
                    self.life = Life::Well;
                    self.needs.renew();
                    self.place(here, shoal);
                }
                return false;
            }
        }
        let threat = here.danger(self.at, 2.6 * self.nature.nerve())
            .or_else(|| hawks.iter().copied().find(|hawk| (*hawk - self.at).length() < 1.7));
        if let Some(from) = threat && self.scare.0 <= 0.0 {
            self.scare = (self.rng.range(0.7, 1.5), from);
        }
        let asleep = Shoal::asleep(&here.day);
        self.feeding = (self.feeding - TICK).max(0.0);
        if asleep {
            self.needs.sleep(TICK);
        } else if self.feeding > 0.0 {
            self.needs.pass(self.nature, &here.day, TICK);
            self.needs.eat(TICK / 8.0);
        } else if here.day.noon() {
            self.needs.rest(TICK);
        } else {
            self.needs.pass(self.nature, &here.day, TICK);
        }
        if self.feeding <= 0.0 && !asleep && self.needs.peckish(&here.day) {
            self.feeding = self.rng.range(6.0, 11.0);
        }
        let wanted = if self.scare.0 > 0.0 {
            self.scare.0 -= TICK;
            let dash = 3.6 * smoothstep(0.0, 0.5, self.scare.0) + 0.6;
            let aside = Vec3::new(self.station.z, 0.0, -self.station.x) * 0.5;
            (flat(self.at - self.scare.1).normalized_or(self.facing) + aside).normalized_or(self.facing) * dash
        } else {
            let mut place = self.station(here, shoal);
            if self.feeding > 1.0 {
                // Head down to the weed, with little pulls at it.
                place.y = here.ground(place) + 0.13 + 0.05 * (here.time * 3.0 + self.size * 50.0).sin();
            }
            let to = place - self.at;
            let lead = toward(shoal.yaw, 0.0) * shoal.speed;
            let pull = to * 1.3;
            lead + pull * (1.6 / pull.length().max(1.6))
        };
        self.velocity = self.velocity + (wanted - self.velocity) * ease(if self.scare.0 > 0.0 { 9.0 } else { 3.0 });
        let next = self.at + self.velocity * TICK;
        let edge = here.day.sea - 0.38;
        if here.ground(next) < edge || here.ground(self.at) >= edge {
            here.glide(&mut self.at, &mut self.velocity, 0.05);
        } else {
            // Up against the beach: turn along it.
            self.velocity = self.velocity * 0.9;
            self.at.y -= 0.2 * TICK;
        }
        let level = self.level(here);
        self.at.y += (level - self.at.y).clamp(-0.8 * TICK, (0.8 + 2.5 * self.velocity.length()) * TICK);
        let was = self.facing;
        self.facing = self.facing.lerp(self.velocity.normalized_or(self.facing), ease(8.0)).normalized_or(self.facing);
        let turned = turn_between(yaw_of(was), yaw_of(self.facing)) / TICK;
        let glint = 0.55 * smoothstep(0.55, 1.0, (here.time * 0.9 + self.size * 70.0).sin());
        self.roll += ((turned * 0.45).clamp(-0.8, 0.8) + glint - self.roll) * ease(4.0);
        self.beat = (self.beat + TICK * (6.0 + 9.0 * self.velocity.length())).rem_euclid(TAU);
        false
    }

    fn pose(&self, root: u32, out: &mut Vec<Instance>, absent: bool) {
        let limp = self.life.limp();
        let work = (0.45 + 0.35 * self.velocity.length()).min(1.2) * (1.0 - limp);
        let wag = self.beat.sin() * work;
        // The head swings a little against the tail.
        let level = Vec3::new(-self.facing.z, 0.0, self.facing.x).normalized_or(RIGHT);
        let forward = (self.facing + level * (0.13 * wag)).normalized_or(self.facing);
        let up = (UP + level * self.roll.tan()).lerp(level, 0.95 * limp);
        let up = (up - forward * up.dot(forward)).normalized_or(UP);
        let size = self.size * self.life.size();
        let nose = self.at + forward * (FISH_LENGTH * 0.45 * self.size);
        let mut part = bent(moving(root, nose, from_frame(forward.cross(up), forward, up), size * FISH_SCALE), 1.7 * wag, 0.0);
        if size <= 0.0 || absent {
            part.flags |= Instance::HIDDEN;
        }
        out.push(part);
    }

    fn touched(&self, blow: &Blow) -> bool {
        cut_by(blow, self.at, 0.09 * self.size)
    }

    fn fell(&mut self, blow: &Blow) {
        self.life = Life::Fallen(0.0);
        self.velocity = flat(blow.motion()) * 0.5;
    }
}

// ---------------------------------------------------------------- everything

const PUFFS: usize = 6;
const PUFF_LIFE: f32 = 3.6;
/// Instances the animals take every frame, whether present or not.
pub const SLOTS: usize = PUFFS + GULLS * GULL_PARTS + CRABS * CRAB_PARTS + FINCHES * FINCH_PARTS + HERD * DEER_PARTS
    + BUTTERFLIES * BUTTERFLY_PARTS + FISH;

#[derive(Clone, Copy, Debug)]
struct Puff {
    at: Vec3,
    age: f32,
    size: f32,
}

/// Takes a free slot for a new cloud of petals, or the oldest one's.
fn release(puffs: &mut [Option<Puff>; PUFFS], at: Vec3, size: f32) {
    let age = |slot: &Option<Puff>| slot.map_or(f32::INFINITY, |puff| puff.age);
    if let Some(slot) = puffs.iter_mut().max_by(|a, b| age(a).total_cmp(&age(b))) {
        *slot = Some(Puff { at, age: 0.0, size });
    }
}

/// Root clusters of everything the animals are made of.
#[derive(Debug, Default)]
struct Roots {
    petals: u32,
    gull: Vec<u32>,
    crab: Vec<u32>,
    finch: Vec<u32>,
    deer: Vec<u32>,
    butterfly: Vec<u32>,
    fish: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Wildlife {
    roots: Arc<Roots>,
    sites: Arc<Sites>,
    gulls: Vec<Gull>,
    /// Which beach each flock keeps to.
    flocks: [Option<usize>; FLOCKS],
    crabs: Vec<Crab>,
    shore: Option<usize>,
    finches: Vec<Finch>,
    parties: [Option<usize>; PARTIES],
    herd: Vec<Deer>,
    meadow: Option<usize>,
    /// Where the herd grazes at the moment, and seconds until it moves on.
    pasture: (Vec3, f32),
    butterflies: Vec<Butterfly>,
    fish: Vec<Fish>,
    shoal: Shoal,
    water: Option<usize>,
    puffs: [Option<Puff>; PUFFS],
    clock: f32,
    /// Time not yet lived through, less than a tick.
    lag: f32,
    eye: Option<Camera>,
    day: Day,
    /// How many hunts of the gulls came off, and how many did not.
    pub hunts: (u32, u32),
    wind: Vec3,
    alarms: Vec<(Vec3, f32)>,
    before: Vec<Instance>,
    now: Vec<Instance>,
}

impl Wildlife {
    /// Populates an island.
    pub fn settle(world: &mut World, seed: u64) -> Self {
        type Maker = fn() -> Vec<SourceSurfel>;
        let jobs: Vec<(&str, Maker)> = vec![
            ("petals", petals),
            ("gull", gull_body),
            ("gull head", gull_head),
            ("gull arm", || gull_arm(1.0)),
            ("gull arm", || gull_arm(-1.0)),
            ("gull hand", || gull_hand(1.0)),
            ("gull hand", || gull_hand(-1.0)),
            ("gull leg", gull_leg),
            ("gull folded", gull_folded),
            ("crab", crab_body),
            ("crab legs", || crab_legs(0)),
            ("crab legs", || crab_legs(1)),
            ("crab legs", || mirrored(&crab_legs(0))),
            ("crab legs", || mirrored(&crab_legs(1))),
            ("burrow", burrow),
            ("robin", || finch_body(0, true)),
            ("robin aloft", || finch_body(0, false)),
            ("robin wing", || finch_wing(0, 1.0)),
            ("robin wing", || finch_wing(0, -1.0)),
            ("tit", || finch_body(1, true)),
            ("tit aloft", || finch_body(1, false)),
            ("tit wing", || finch_wing(1, 1.0)),
            ("tit wing", || finch_wing(1, -1.0)),
            ("deer", deer_torso),
            ("deer neck", deer_neck),
            ("doe head", || deer_head(false)),
            ("stag head", || deer_head(true)),
            ("deer tail", deer_tail),
            ("deer foreleg", || deer_thigh(false)),
            ("deer shin", || deer_shin(false)),
            ("deer thigh", || deer_thigh(true)),
            ("deer shin", || deer_shin(true)),
            ("monarch", || butterfly_half(0, 1.0)),
            ("monarch", || butterfly_half(0, -1.0)),
            ("white", || butterfly_half(1, 1.0)),
            ("white", || butterfly_half(1, -1.0)),
            ("blue", || butterfly_half(2, 1.0)),
            ("blue", || butterfly_half(2, -1.0)),
            ("brimstone", || butterfly_half(3, 1.0)),
            ("brimstone", || butterfly_half(3, -1.0)),
            ("fish", fish),
        ];
        let numbers: Vec<usize> = (0..jobs.len()).collect();
        let made = parallel_map(&numbers, |&index| {
            let (name, make) = jobs[index];
            super::cache::keep(&format!("animal-{index}"), || SurfelAsset::build(name, make()))
        });
        let roots: Vec<u32> = made.iter().map(|asset| world.add_asset(asset)).collect();
        let sites = Sites::survey(world, seed);
        if let Some(beach) = sites.beaches.iter().min_by(|a, b| (**a - world.start.0).length().total_cmp(&(**b - world.start.0).length())) {
            println!("  gulls rest at={:.1},{:.1},{:.1}", beach.x, beach.y, beach.z);
        }
        Self {
            roots: Arc::new(Roots {
                petals: roots[0],
                gull: roots[1..9].to_vec(),
                crab: roots[9..15].to_vec(),
                finch: roots[15..23].to_vec(),
                deer: roots[23..32].to_vec(),
                butterfly: roots[32..40].to_vec(),
                fish: roots[40],
            }),
            gulls: (0..GULLS).map(|index| Gull::hatch(index, seed)).collect(),
            crabs: (0..CRABS).map(|index| Crab::hatch(index, seed)).collect(),
            finches: (0..FINCHES).map(|index| Finch::hatch(index, seed)).collect(),
            herd: (0..HERD).map(|index| Deer::hatch(index, seed)).collect(),
            butterflies: (0..BUTTERFLIES).map(|index| Butterfly::hatch(index, seed)).collect(),
            fish: (0..FISH).map(|index| Fish::hatch(index, seed)).collect(),
            sites: Arc::new(sites),
            ..Self::default()
        }
    }

    /// What the animals can tell about the hour, the weather and the viewer.
    pub fn sense(&mut self, environment: &Environment, eye: &Camera) {
        if self.eye.is_none() {
            // Whoever was placed before knowing the hour is placed again.
            (self.flocks, self.parties) = ([None; FLOCKS], [None; PARTIES]);
            (self.shore, self.meadow, self.water) = (None, None, None);
            self.butterflies.iter_mut().for_each(|butterfly| butterfly.home = None);
        }
        self.eye = Some(*eye);
        self.day = Day::read(environment);
        self.wind = Vec3::new(environment.wind_heading.cos(), 0.0, environment.wind_heading.sin()) * environment.wind;
    }

    /// Lives through `dt` seconds.
    pub fn update(&mut self, dt: f32, terrain: &Terrain, colliders: &Colliders, player: Option<&Player>) {
        if self.gulls.is_empty() {
            return;
        }
        let walker = player.map(|player| Walker { at: player.position, speed: player.velocity.length() });
        self.lag += dt.clamp(0.0, 0.25);
        while self.lag > TICK * 0.999 {
            self.lag = (self.lag - TICK).max(0.0);
            self.tick(terrain, colliders, walker);
            self.before = std::mem::take(&mut self.now);
            self.now = self.pose();
        }
    }

    fn tick(&mut self, terrain: &Terrain, colliders: &Colliders, walker: Option<Walker>) {
        self.clock += TICK;
        let alarms = std::mem::take(&mut self.alarms);
        let sites = self.sites.clone();
        let here = Here {
            terrain, colliders, sites: &sites, eye: self.eye, walker, alarms: &alarms,
            day: self.day, wind: self.wind, time: self.clock,
        };
        for flock in 0..FLOCKS {
            let home = self.flocks[flock];
            let away = self.gulls.iter().filter(|gull| gull.flock == flock && gull.life.well()).all(|gull| here.unseen(gull.at, 170.0));
            if home.is_some() && !away {
                continue;
            }
            let taken: Vec<usize> = (0..FLOCKS).filter(|&other| other != flock).filter_map(|other| self.flocks[other]).collect();
            if let Some(site) = here.resettle(&sites.beaches, home, &taken, RANGE, 60.0, 190.0) {
                self.flocks[flock] = Some(site);
                for gull in self.gulls.iter_mut().filter(|gull| gull.flock == flock && gull.life.well()) {
                    gull.place(&here, site);
                }
            }
        }
        self.pick_prey(&here);
        for index in 0..GULLS {
            let Some(home) = self.flocks[self.gulls[index].flock] else { continue };
            let quarry = self.gulls[index].prey.and_then(|prey| self.quarry(prey));
            let gull = &mut self.gulls[index];
            let hunting = matches!(gull.mode, Flight::Stoop(_));
            if gull.step(&here, home, quarry) {
                release(&mut self.puffs, gull.at, 0.9);
            }
            self.hunts.1 += u32::from(hunting && gull.prey.is_none());
        }
        self.snatch(&here);
        self.crawl(&here);
        self.flit(&here);
        self.graze(&here);
        self.flutter(&here);
        self.swim(&here);
        for puff in self.puffs.iter_mut().flatten() {
            puff.age += TICK;
            puff.at = puff.at + (here.wind * 0.9 + UP * (0.5 - 0.1 * puff.age)) * TICK;
        }
        for slot in &mut self.puffs {
            *slot = slot.filter(|puff| puff.age < PUFF_LIFE);
        }
    }

    /// Where a gull has to go for its prey, while that can be had at all.
    fn quarry(&self, prey: Prey) -> Option<Vec3> {
        match prey {
            Prey::Crab(index) => Some(&self.crabs[index]).filter(|crab| crab.life.well() && crab.sunk < 0.4).map(|crab| crab.at + UP * 0.05),
            Prey::Fish(index) => Some(&self.fish[index]).filter(|fish| fish.life.well()).map(|fish| fish.at),
        }
    }

    /// Sends hungry gulls after crabs and fish, few at a time, and only while
    /// there are plenty of either.
    fn pick_prey(&mut self, here: &Here) {
        let hungry = |gull: &Gull| {
            gull.life.well() && gull.mode == Flight::Soar && gull.prey.is_none() && gull.timer < 6.0
                && gull.needs.peckish(&here.day) && !here.day.abed(gull.nature)
        };
        let hunters = self.gulls.iter().filter(|gull| matches!(gull.mode, Flight::Stoop(_))).count();
        if hunters >= HUNTERS {
            return;
        }
        let Some(index) = (0..GULLS).find(|&index| hungry(&self.gulls[index])) else { return };
        // Big crabs are more than a gull can carry.
        let light = |crab: &usize| self.crabs[*crab].size < 1.12;
        let crabs = self.crabs.iter().filter(|crab| crab.life.well()).count() > CRABS / 2;
        let fish = self.fish.iter().filter(|fish| fish.life.well()).count() > FISH * 2 / 3;
        let prey = (0..CRABS).filter(|crab| crabs && light(crab)).map(Prey::Crab).chain((0..FISH).filter(|_| fish).map(Prey::Fish));
        let at = self.gulls[index].at;
        let choice = prey
            .filter_map(|prey| self.quarry(prey).map(|place| (prey, place)))
            // Within its reach under water, and nobody about.
            .filter(|(_, place)| place.y > here.day.sea - 1.0)
            .filter(|(_, place)| here.walker.is_none_or(|walker| (walker.at - *place).length() > 13.0))
            .map(|(prey, place)| {
                // Some prefer crabs, others fish.
                let liked = matches!(prey, Prey::Crab(_)) == index.is_multiple_of(2);
                (prey, flat(place - at).length() + if liked { 0.0 } else { 30.0 })
            })
            .filter(|(_, distance)| *distance < 85.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((prey, _)) = choice {
            (self.gulls[index].prey, self.gulls[index].mode) = (Some(prey), Flight::Stoop(0.0));
        }
    }

    /// The moment a gull reaches its prey, and what becomes of that.
    fn snatch(&mut self, here: &Here) {
        for index in 0..GULLS {
            let Some(prey) = self.gulls[index].prey else { continue };
            let beak = self.gulls[index].beak();
            if matches!(self.gulls[index].mode, Flight::Stoop(_)) && self.gulls[index].life.well() {
                let near = self.quarry(prey).is_some_and(|place| (place - beak).length() < 0.42);
                if !near {
                    continue;
                }
                let luck = self.gulls[index].rng.unit();
                let slips = match prey {
                    Prey::Crab(crab) => self.crabs[crab].hurried > 0.0 && luck < 0.4,
                    Prey::Fish(_) => luck < 0.5,
                };
                let gull = &mut self.gulls[index];
                gull.velocity = gull.velocity * 0.55 + UP * 3.0;
                gull.mode = Flight::Soar;
                if slips {
                    gull.miss();
                    self.hunts.1 += 1;
                    if let Prey::Crab(crab) = prey {
                        self.crabs[crab].flee(here, beak);
                    }
                    continue;
                }
                (gull.caught, gull.timer) = (true, 1.5);
                self.hunts.0 += 1;
            }
            let gull = &mut self.gulls[index];
            if !gull.caught {
                continue;
            }
            // Eaten up, or dropped by a gull that was struck down.
            let eaten = gull.mode == Flight::Stand && gull.meal <= 0.0;
            let dropped = !gull.life.well();
            let left = if gull.mode == Flight::Stand { (gull.meal / (MEAL * 0.6)).clamp(0.05, 1.0) } else { 1.0 };
            let wait = 40.0 + 50.0 * gull.rng.unit();
            let (across, drift) = (Vec3::new(gull.yaw.cos(), 0.0, gull.yaw.sin()), gull.velocity);
            if eaten || dropped {
                (gull.caught, gull.prey) = (false, None);
            }
            let life = if eaten { Life::Gone(wait) } else if dropped { Life::Fallen(0.0) } else { Life::Caught(left) };
            match prey {
                Prey::Crab(index) => {
                    let crab = &mut self.crabs[index];
                    // Held by a leg, it hangs below the tip of the beak.
                    let hold = beak + UP.cross(across) * (0.09 * crab.size) - UP * (0.13 * crab.size);
                    crab.at = Vec3::new(hold.x, hold.y.max(here.ground(hold)), hold.z);
                    (crab.life, crab.velocity, crab.sunk) = (life, Vec3::ZERO, 0.0);
                    if dropped && here.ground(crab.at) > here.day.sea + 0.1 {
                        // It gets away with a fright.
                        (crab.life, crab.target) = (Life::Well, crab.at);
                        crab.flee(here, beak);
                    }
                }
                Prey::Fish(index) => {
                    let fish = &mut self.fish[index];
                    (fish.life, fish.velocity, fish.facing) = (life, drift, across);
                    fish.at = Vec3::new(beak.x, beak.y.max(here.ground(beak) + 0.02), beak.z);
                }
            }
        }
        // Nobody holds it any more: its gull went to live elsewhere.
        let held = |prey: Prey| self.gulls.iter().any(|gull| gull.caught && gull.prey == Some(prey));
        for index in 0..CRABS {
            if matches!(self.crabs[index].life, Life::Caught(_)) && !held(Prey::Crab(index)) {
                self.crabs[index].life = Life::Gone(20.0);
            }
        }
        for index in 0..FISH {
            if matches!(self.fish[index].life, Life::Caught(_)) && !held(Prey::Fish(index)) {
                self.fish[index].life = Life::Gone(20.0);
            }
        }
    }

    /// Gulls on their way down, for those they may be after.
    fn hawks(&self) -> Vec<Vec3> {
        self.gulls.iter().filter(|gull| matches!(gull.mode, Flight::Stoop(_)) && gull.life.well()).map(|gull| gull.at).collect()
    }

    /// The animal closest to `p`, and what it is doing.
    pub fn nearest(&self, p: Vec3) -> Option<Sighting> {
        let day = &self.day;
        let there = |life: Life| matches!(life, Life::Well | Life::Caught(_));
        let seen = |kind: &'static str, at: Vec3, nature: Nature, doing: &'static str| {
            Sighting { kind, at, distance: (at - p).length(), temper: nature.word(), doing }
        };
        let mut all: Vec<Sighting> = Vec::new();
        all.extend(self.gulls.iter().filter(|a| there(a.life) && self.flocks[a.flock].is_some()).map(|a| seen("gull", a.at, a.nature, a.doing(day))));
        all.extend(self.crabs.iter().filter(|a| there(a.life) && self.shore.is_some()).map(|a| seen("crab", a.at, a.nature, a.doing(day))));
        all.extend(self.finches.iter().filter(|a| there(a.life) && self.parties[a.party].is_some())
            .map(|a| seen(["robin", "tit"][a.kind], a.at, a.nature, a.doing())));
        all.extend(self.herd.iter().filter(|a| there(a.life) && self.meadow.is_some())
            .map(|a| seen(if a.stag { "stag" } else if a.size < 0.8 { "fawn" } else { "doe" }, a.at, a.nature, a.doing())));
        all.extend(self.butterflies.iter().filter(|a| there(a.life) && a.home.is_some() && !day.winter)
            .map(|a| seen("butterfly", a.at, a.nature, a.doing(day))));
        all.extend(self.fish.iter().filter(|a| there(a.life) && self.water.is_some()).map(|a| seen("fish", a.at, a.nature, a.doing(day))));
        all.into_iter().min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    fn crawl(&mut self, here: &Here) {
        if (self.crabs.iter().filter(|crab| crab.life.well()).all(|crab| here.unseen(crab.at, 70.0)) || self.shore.is_none())
            && let Some(site) = here.resettle(&here.sites.beaches, self.shore, &[], RANGE, 0.0, 90.0)
        {
            self.shore = Some(site);
            for crab in self.crabs.iter_mut().filter(|crab| crab.life.well()) {
                if !crab.place(here, site) {
                    crab.life = Life::Gone(5.0);
                }
            }
        }
        let Some(home) = self.shore else { return };
        let hawks = self.hawks();
        for crab in &mut self.crabs {
            if crab.step(here, home, &hawks) {
                release(&mut self.puffs, crab.at, 0.5);
            }
        }
    }

    fn flit(&mut self, here: &Here) {
        for party in 0..PARTIES {
            let home = self.parties[party];
            let mut members = self.finches.iter().filter(|finch| finch.party == party && finch.life.well());
            if home.is_none() || members.all(|finch| here.unseen(finch.at, 110.0)) {
                let taken: Vec<usize> = (0..PARTIES).filter(|&other| other != party).filter_map(|other| self.parties[other]).collect();
                if let Some(site) = here.resettle(&here.sites.woods, home, &taken, RANGE * 0.6, GROVE, 120.0) {
                    self.parties[party] = Some(site);
                    let around = self.gathering(here, site, party);
                    for index in 0..FINCHES {
                        let taken = self.taken_perches();
                        let finch = &mut self.finches[index];
                        if finch.party == party && finch.life.well() {
                            finch.place(here, site, around, &taken);
                        }
                    }
                }
            }
            let Some(home) = self.parties[party] else { continue };
            let around = self.gathering(here, home, party);
            for index in 0..FINCHES {
                let taken = self.taken_perches();
                let finch = &mut self.finches[index];
                if finch.party == party && finch.step(here, home, around, &taken) {
                    release(&mut self.puffs, finch.at, 0.4);
                }
            }
        }
    }

    fn taken_perches(&self) -> [Vec3; FINCHES] {
        std::array::from_fn(|index| self.finches[index].perch.0)
    }

    /// The perch a party keeps around for now; every so often it is another.
    fn gathering(&self, here: &Here, home: usize, party: usize) -> Vec3 {
        let turn = (here.time / 17.0 + party as f32 * 0.4) as usize;
        let perches = &here.sites.perches[home];
        perches[(turn * 29 + party * 7) % perches.len()].0
    }

    fn graze(&mut self, here: &Here) {
        let hidden = self.herd.iter().filter(|deer| deer.life.well()).all(|deer| here.unseen(deer.at, 160.0));
        if (hidden || self.meadow.is_none())
            && let Some(site) = here.resettle(&here.sites.meadows, self.meadow, &[], RANGE, 0.0, 170.0)
        {
            self.meadow = Some(site);
            self.pasture = (here.sites.meadows[site], 50.0);
            let bedded = here.day.abed(EVEN) || here.day.noon();
            for deer in self.herd.iter_mut().filter(|deer| deer.life.well()) {
                let at = if bedded {
                    deer.bed(here, here.sites.larder.shade[site])
                } else {
                    deer.spot_near(here, self.pasture.0, 9.0).unwrap_or(self.pasture.0)
                };
                deer.put(at, here);
            }
        }
        let Some(mut home) = self.meadow else { return };
        if self.herd.iter().any(|deer| matches!(deer.mood, Mood::Bolt(_)) && deer.life.well()) {
            // They settle down wherever they got away to.
            let fled: Vec<Vec3> = self.herd.iter().filter(|deer| deer.life.well()).map(|deer| deer.at).collect();
            let middle = fled.iter().fold(Vec3::ZERO, |sum, at| sum + *at) / fled.len().max(1) as f32;
            let threat = self.herd.iter().find(|deer| matches!(deer.mood, Mood::Bolt(_))).map_or(middle, |deer| deer.danger);
            let safe = |site: &Vec3| flat(*site - threat).length() > 45.0;
            let nearest = here.sites.meadows.iter().enumerate().filter(|(_, site)| safe(site))
                .min_by(|a, b| flat(*a.1 - middle).length().total_cmp(&flat(*b.1 - middle).length()));
            if let Some((index, site)) = nearest {
                home = index;
                self.meadow = Some(index);
                self.pasture = (*site, 60.0);
            }
        }
        self.pasture.1 -= TICK;
        if self.pasture.1 <= 0.0 {
            self.pasture.1 = 55.0;
            let turn = here.time * 1.7;
            let next = here.sites.meadows[home] + Vec3::new(turn.sin(), 0.0, turn.cos()) * 14.0;
            if Deer::passable(here, next, 1.0) {
                self.pasture.0 = next;
            }
        }
        // Under the trees at noon and by night, out on the grass otherwise.
        let center = if here.day.abed(EVEN) || here.day.noon() { here.sites.larder.shade[home] } else { self.pasture.0 };
        let others: Vec<Vec3> = self.herd.iter().map(|deer| if deer.life.well() { deer.at } else { Vec3::new(1.0e6, 0.0, 0.0) }).collect();
        for deer in &mut self.herd {
            if deer.step(here, center, &others, &here.sites.larder.meadows[home]) {
                release(&mut self.puffs, deer.at + UP * 0.3, 1.8 * deer.size);
            }
        }
    }

    fn flutter(&mut self, here: &Here) {
        let centers: Vec<Vec3> = here.sites.blooms.iter().map(|bloom| bloom.0).collect();
        for index in 0..BUTTERFLIES {
            let home = self.butterflies[index].home;
            if home.is_none() || here.unseen(self.butterflies[index].at, 40.0) && self.butterflies[index].life.well() {
                // Up to two share a bed.
                let taken: Vec<usize> = self.butterflies.iter().enumerate().filter(|(other, _)| other % 2 == index % 2).filter_map(|(_, other)| other.home).collect();
                if let Some(site) = here.resettle(&centers, home, &taken, NEARBY, 0.0, 45.0) {
                    self.butterflies[index].place(here, site);
                }
            }
            if self.butterflies[index].step(here) {
                release(&mut self.puffs, self.butterflies[index].at, 0.2);
            }
        }
    }

    fn swim(&mut self, here: &Here) {
        if (self.water.is_none() || here.unseen(self.shoal.at, 80.0))
            && let Some(site) = here.resettle(&here.sites.shallows, self.water, &[], RANGE * 0.7, 0.0, 90.0)
        {
            self.water = Some(site);
            self.shoal.at = here.sites.shallows[site];
            self.shoal.at.y *= 0.45;
            for fish in self.fish.iter_mut().filter(|fish| fish.life.well()) {
                fish.place(here, &self.shoal);
            }
        }
        let Some(home) = self.water else { return };
        self.shoal.step(here, home);
        let hawks = self.hawks();
        for fish in &mut self.fish {
            if fish.step(here, &self.shoal, &hawks) {
                release(&mut self.puffs, fish.at + UP * 0.1, 0.3);
            }
        }
    }

    fn pose(&self) -> Vec<Instance> {
        let mut out = Vec::with_capacity(SLOTS);
        for puff in &self.puffs {
            out.push(match puff {
                Some(puff) => {
                    let t = puff.age / PUFF_LIFE;
                    // Petals at first; then they turn to light and fade.
                    let opacity = (smoothstep(1.0, 0.5, t) * 255.0) as u32;
                    let fading = if t < 0.5 { 0 } else { Instance::GHOST | opacity << Instance::SHAKE_SHIFT };
                    let spread = puff.size * (0.3 + 1.1 * (1.0 - (1.0 - t).powi(3)));
                    Instance {
                        flags: Instance::MOVING | fading,
                        ..moving(self.roots.petals, puff.at + UP * 0.15, quaternion(UP, puff.age * 0.7), spread)
                    }
                }
                None => Instance { flags: Instance::HIDDEN, ..Instance::default() },
            });
        }
        for gull in &self.gulls {
            gull.pose(&self.roots.gull, &mut out);
        }
        for crab in &self.crabs {
            crab.pose(&self.roots.crab, &mut out);
        }
        for finch in &self.finches {
            finch.pose(&self.roots.finch, &mut out);
        }
        for deer in &self.herd {
            deer.pose(&self.roots.deer, &mut out);
        }
        for butterfly in &self.butterflies {
            butterfly.pose(&self.roots.butterfly, &mut out, self.day.winter);
        }
        for fish in &self.fish {
            fish.pose(self.roots.fish, &mut out, self.water.is_none());
        }
        // No place on this island for a kind: it stays away.
        let present = [
            (GULLS * GULL_PARTS, self.flocks[0].is_some()), (CRABS * CRAB_PARTS, self.shore.is_some()),
            (FINCHES * FINCH_PARTS, self.parties[0].is_some()), (HERD * DEER_PARTS, self.meadow.is_some()),
        ];
        let mut start = PUFFS;
        for (count, here) in present {
            if !here {
                out[start..start + count].iter_mut().for_each(|part| part.flags |= Instance::HIDDEN);
            }
            start += count;
        }
        out
    }

    /// Brings one animal of a kind here, whichever is farthest away. False if
    /// there are none of that kind, or this is no place for one.
    pub fn summon(&mut self, kind: &str, at: Vec3, terrain: &Terrain, colliders: &Colliders) -> bool {
        let ground = terrain.surface(at.x, at.z).0;
        let sites = self.sites.clone();
        let here = Here {
            terrain, colliders, sites: &sites, eye: self.eye, walker: None, alarms: &[],
            day: self.day, wind: self.wind, time: self.clock,
        };
        macro_rules! farthest {
            ($animals:expr, $free:expr) => {
                $animals.iter_mut().filter($free).max_by(|a, b| flat(a.at - at).length().total_cmp(&flat(b.at - at).length()))
            };
        }
        match kind {
            "crab" if self.shore.is_some() => {
                let Some(crab) = farthest!(self.crabs, |crab| !matches!(crab.life, Life::Caught(_))) else { return false };
                crab.at = Vec3::new(at.x, ground, at.z);
                (crab.life, crab.target, crab.velocity, crab.over) = (Life::Well, crab.at, Vec3::ZERO, 0.0);
                crab.up = terrain.normal(at.x, at.z);
                (crab.sunk, crab.task, crab.timer) = (0.0, Task::Idle, 3.0);
            }
            "gull" if self.flocks[0].is_some() => {
                let Some(gull) = farthest!(self.gulls, |gull| gull.prey.is_none() && !gull.caught) else { return false };
                gull.at = Vec3::new(at.x, ground.max(0.0) + 6.0, at.z);
                gull.velocity = toward(gull.yaw, 0.0) * CRUISE;
                (gull.life, gull.mode, gull.fold, gull.timer, gull.startled) = (Life::Well, Flight::Soar, 0.0, 30.0, None);
                (gull.foraging, gull.nest) = (false, None);
            }
            "deer" if self.meadow.is_some() => {
                let Some(deer) = farthest!(self.herd, |_| true) else { return false };
                deer.put(Vec3::new(at.x, ground, at.z), &here);
                (deer.life, deer.fall.0) = (Life::Well, 0.0);
            }
            "butterfly" if !self.day.winter => {
                let Some(butterfly) = farthest!(self.butterflies, |_| true).filter(|butterfly| butterfly.home.is_some()) else { return false };
                butterfly.at = Vec3::new(at.x, ground + 1.2, at.z);
                (butterfly.life, butterfly.settled, butterfly.basking) = (Life::Well, false, false);
            }
            _ => return false,
        }
        true
    }

    /// The animals as they look right now.
    pub fn instances(&self) -> impl Iterator<Item = Instance> + '_ {
        let blend = (self.lag / TICK).clamp(0.0, 1.0);
        self.now.iter().enumerate().map(move |(index, now)| match self.before.get(index) {
            Some(before) => halfway(before, now, blend),
            None => *now,
        })
    }

    /// Fells whatever the blade passes through, and frightens the rest.
    /// `bites` are the places where the same blow cut scenery. Returns how
    /// many animals fell.
    pub fn strike(&mut self, blow: &Blow, bites: &[Vec3]) -> usize {
        let mut felled = 0;
        // How far each kind's fright carries.
        macro_rules! sweep {
            ($($animals:expr, $reach:expr;)*) => {$(
                for animal in $animals.iter_mut().filter(|animal| animal.life.well()) {
                    if animal.touched(blow) {
                        animal.fell(blow);
                        self.alarms.push((animal.at, $reach));
                        felled += 1;
                    }
                }
            )*};
        }
        sweep! {
            self.gulls, 30.0;
            self.crabs, 12.0;
            self.finches, 25.0;
            self.herd, 45.0;
            self.butterflies, 4.0;
            self.fish, 6.0;
        }
        self.alarms.extend(bites.iter().map(|bite| (*bite, 22.0)));
        self.alarms.push((blow.origin, 9.0));
        felled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::player::Controls;
    use crate::world::play::Play;
    use crate::world::renderer::MAX_PARTS;
    use crate::world::scenes::Scene;
    use std::sync::OnceLock;

    fn island() -> &'static World {
        static WORLD: OnceLock<World> = OnceLock::new();
        WORLD.get_or_init(|| World::build(&Scene::Island, 7).unwrap())
    }

    /// Animals that have lived for a while with nobody but a camera around.
    fn undisturbed(eye: Vec3, seconds: f32) -> Wildlife {
        let world = island();
        let mut wildlife = world.wildlife.clone();
        wildlife.sense(&Environment { hour: 11.0, ..Environment::default() }, &Camera::looking_at(eye, eye + BACK, 60.0));
        run(&mut wildlife, seconds, None);
        wildlife
    }

    fn run(wildlife: &mut Wildlife, seconds: f32, player: Option<&Player>) {
        let world = island();
        for _ in 0..(seconds * 60.0) as usize {
            wildlife.update(TICK, &world.terrain, &world.colliders, player);
        }
    }

    fn walker(at: Vec3, speed: f32) -> Player {
        let mut player = Player::new(at, 0.0);
        player.velocity = RIGHT * speed;
        player
    }

    fn at_the_beach() -> Vec3 {
        let start = island().start.0;
        let sites = &island().wildlife.sites;
        *sites.beaches.iter().min_by(|a, b| (**a - start).length().total_cmp(&(**b - start).length())).unwrap()
    }

    fn assert_sound(wildlife: &Wildlife) {
        let world = island();
        let ground = |p: Vec3| world.terrain.surface(p.x, p.z).0;
        for part in wildlife.now.iter().filter(|part| part.flags & Instance::HIDDEN == 0) {
            let turned: f32 = part.rotation.iter().map(|c| c * c).sum();
            assert!(part.position.iter().all(|c| c.is_finite()) && (turned - 1.0).abs() < 1.0e-3 && part.scale > 0.0, "{part:?}");
        }
        for deer in wildlife.herd.iter().filter(|deer| deer.life.well()) {
            assert!(world.terrain.height(deer.at.x, deer.at.z) > 1.2, "a deer in the sea: {deer:?}");
            assert!((deer.at.y - ground(deer.at)).abs() < 0.5, "a deer off the ground: {} {deer:?}", ground(deer.at));
            let trunk = world.colliders.touch(deer.at + UP * (BARREL * deer.size), 0.12 * deer.size);
            assert!(trunk.is_none(), "a deer in a trunk: {deer:?}");
            for hoof in &deer.hooves {
                assert!(hoof.at.y > ground(hoof.at) - 0.12, "a hoof in the ground: {deer:?}");
            }
        }
        for crab in wildlife.crabs.iter().filter(|crab| crab.life.well() && !wildlife.gulls.iter().any(|gull| !gull.life.well())) {
            assert!(world.terrain.height(crab.at.x, crab.at.z) > wildlife.day.sea, "a crab went swimming: {crab:?}");
            assert!((crab.at.y - ground(crab.at)).abs() < 0.12, "a crab off the sand: {crab:?}");
        }
        for fish in wildlife.fish.iter().filter(|fish| fish.life.well()) {
            assert!(fish.at.y < wildlife.day.sea && fish.at.y > ground(fish.at) - 0.02, "a fish out of water: {fish:?}");
        }
        for gull in &wildlife.gulls {
            // After a fish they go under for a moment, but never deep.
            let low = ground(gull.at).max(wildlife.day.sea - if gull.life.well() { 1.5 } else { 0.05 });
            assert!(gull.at.y > low + 0.03, "a gull underground: {gull:?} over {low}");
        }
        for finch in &wildlife.finches {
            assert!(finch.at.y > ground(finch.at).max(wildlife.day.sea - 0.05) + 0.01, "a songbird underground: {finch:?}");
        }
    }

    #[test]
    fn the_same_seed_and_time_give_the_same_animals_at_any_frame_rate() {
        let world = island();
        let mut runs = [1.0f32, 0.5, 2.0].map(|pace| {
            let mut wildlife = world.wildlife.clone();
            for _ in 0..(600.0 / pace) as usize {
                wildlife.update(TICK * pace, &world.terrain, &world.colliders, Some(&walker(world.start.0, 0.0)));
            }
            wildlife.instances().collect::<Vec<_>>()
        });
        assert_eq!(runs[0], runs[1]);
        assert_eq!(runs[0], runs[2]);
        assert!(runs[2].pop().is_some());
    }

    /// Chases them all over the island and watches every single step.
    #[test]
    fn nobody_walks_through_the_ground_or_into_the_sea_or_jumps_about() {
        let world = island();
        let beach = at_the_beach();
        let meadow = undisturbed(world.start.0, 0.1).pasture.0;
        let water = undisturbed(beach, 0.1).shoal.at;
        for (goal, speed) in [(beach, 7.0f32), (meadow, 9.0), (water, 3.0), (world.start.0, 2.0)] {
            let mut wildlife = undisturbed(goal + RIGHT * 25.0, 1.0);
            let mut chaser = goal + RIGHT * 25.0;
            for frame in 0..60 * 50 {
                // Now after one kind, now after another, with rests in between.
                let prey = match (frame / 400) % 4 {
                    0 => wildlife.herd[frame / 97 % HERD].at,
                    1 => wildlife.crabs[frame / 97 % CRABS].at,
                    2 => wildlife.gulls[frame / 97 % GULLS].at,
                    _ => goal,
                };
                let to = flat(prey - chaser);
                if to.length() < 90.0 && frame % 700 > 100 {
                    chaser = chaser + to.normalized_or(RIGHT) * (speed * TICK).min(to.length());
                }
                chaser.y = world.terrain.height(chaser.x, chaser.z).max(-1.0);
                wildlife.sense(&Environment { hour: 11.0, ..Environment::default() }, &Camera::looking_at(chaser + UP * 2.0, goal, 60.0));
                let before = wildlife.now.clone();
                wildlife.update(TICK, &world.terrain, &world.colliders, Some(&walker(chaser, speed)));
                assert_sound(&wildlife);
                assert_eq!(wildlife.instances().count(), SLOTS);
                for (index, (old, new)) in before.iter().zip(&wildlife.now).enumerate().skip(PUFFS) {
                    let place = |part: &Instance| Vec3::new(part.position[0], part.position[1], part.position[2]);
                    let near = (place(old) - chaser).length() < 30.0 && (place(new) - chaser).length() < 30.0;
                    if near && (old.flags | new.flags) & Instance::HIDDEN == 0 {
                        let step = (place(new) - place(old)).length();
                        assert!(step < 0.6, "slot {index} jumped {step} m at {frame}: {old:?} to {new:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn they_keep_away_from_the_player() {
        let beach = at_the_beach();
        let mut wildlife = undisturbed(beach, 3.0);
        let standing: Vec<usize> = (0..GULLS).filter(|&index| wildlife.gulls[index].mode == Flight::Stand && (wildlife.gulls[index].at - beach).length() < 12.0).collect();
        assert!(!standing.is_empty(), "no gull rests here");
        run(&mut wildlife, 4.0, Some(&walker(beach, 5.0)));
        for index in standing {
            let gull = &wildlife.gulls[index];
            assert!(gull.mode != Flight::Stand && gull.at.y > beach.y + 2.0, "{gull:?}");
        }
        for crab in &wildlife.crabs {
            assert!((crab.at - beach).length() > 2.5 || crab.sunk > 0.9, "{crab:?}");
        }
        let start = island().start.0;
        let mut wildlife = undisturbed(start, 3.0);
        let pasture = wildlife.pasture.0;
        // From calm to alarmed: strolling far off troubles nobody.
        run(&mut wildlife, 3.0, Some(&walker(pasture + RIGHT * 45.0, 1.0)));
        assert!(wildlife.herd.iter().all(|deer| !matches!(deer.mood, Mood::Bolt(_))));
        run(&mut wildlife, 6.0, Some(&walker(pasture, 6.0)));
        for deer in &wildlife.herd {
            assert!((deer.at - pasture).length() > 16.0, "{deer:?}");
        }
        let perch = wildlife.finches[0].at;
        run(&mut wildlife, 2.5, Some(&walker(perch, 6.0)));
        assert!(wildlife.finches.iter().all(|finch| (finch.at - perch).length() > 5.0));
        let shoal = wildlife.shoal.at;
        run(&mut wildlife, 2.0, Some(&walker(shoal, 2.0)));
        assert!(wildlife.fish.iter().filter(|fish| (fish.at - shoal).length() > 1.5).count() > FISH * 3 / 4);
    }

    #[test]
    fn birds_and_butterflies_roost_at_night() {
        let mut wildlife = undisturbed(at_the_beach(), 1.0);
        wildlife.day.hour = 23.0;
        run(&mut wildlife, 90.0, None);
        assert!(wildlife.gulls.iter().filter(|gull| gull.mode == Flight::Stand).count() >= GULLS - 1);
        assert!(wildlife.finches.iter().all(|finch| finch.sitting));
        assert!(wildlife.butterflies.iter().all(|butterfly| butterfly.settled && butterfly.open < 0.1));
    }

    /// A whole day beside the sea, thirty seconds to the hour: what everybody
    /// did, and how it left them.
    fn live_a_day(watch: bool) -> (Wildlife, std::collections::BTreeSet<&'static str>) {
        const HOUR: usize = 30 * 60;
        let world = island();
        let beach = at_the_beach();
        let eye = Camera::looking_at(beach + UP * 2.0, beach + BACK, 60.0);
        let mut wildlife = world.wildlife.clone();
        let mut deeds = std::collections::BTreeSet::new();
        let mut starved = [0usize; HERD + GULLS + CRABS + FINCHES + BUTTERFLIES + FISH];
        for tick in 0..24 * HOUR {
            if tick % 30 == 0 {
                wildlife.sense(&Environment { hour: 4.0 + tick as f32 / HOUR as f32, ..Environment::default() }, &eye);
            }
            wildlife.update(TICK, &world.terrain, &world.colliders, None);
            if !watch || tick % 20 != 0 {
                continue;
            }
            assert_sound(&wildlife);
            // Only the living go hungry: a caught one's needs stand still.
            let hunger = wildlife.herd.iter().map(|a| (a.life, a.needs)).chain(wildlife.gulls.iter().map(|a| (a.life, a.needs)))
                .chain(wildlife.crabs.iter().map(|a| (a.life, a.needs))).chain(wildlife.finches.iter().map(|a| (a.life, a.needs)))
                .chain(wildlife.butterflies.iter().map(|a| (a.life, a.needs))).chain(wildlife.fish.iter().map(|a| (a.life, a.needs)));
            for (index, ((life, needs), starved)) in hunger.zip(&mut starved).enumerate() {
                *starved = if life.well() && needs.hunger > 0.97 { *starved + 20 } else { 0 };
                assert!(*starved < 150 * 60, "animal {index} starves: {needs:?}");
            }
            for deer in &wildlife.herd {
                assert!((deer.at - beach).length() < 400.0, "ran away: {deer:?}");
            }
            let day = &wildlife.day;
            deeds.extend(wildlife.gulls.iter().filter(|a| a.life.well()).map(|a| a.doing(day)));
            deeds.extend(wildlife.crabs.iter().filter(|a| a.life.well()).map(|a| a.doing(day)));
            deeds.extend(wildlife.finches.iter().map(|a| a.doing()));
            deeds.extend(wildlife.herd.iter().map(|a| a.doing()));
            deeds.extend(wildlife.butterflies.iter().map(|a| a.doing(day)));
            deeds.extend(wildlife.fish.iter().filter(|a| a.life.well()).map(|a| a.doing(day)));
        }
        (wildlife, deeds)
    }

    #[test]
    fn a_day_has_meals_rest_sleep_and_hunts_and_is_the_same_every_time() {
        island();
        let ((wildlife, deeds), (again, _)) = std::thread::scope(|scope| {
            let other = scope.spawn(|| live_a_day(false));
            (live_a_day(true), other.join().unwrap())
        });
        println!("DEEDS {deeds:#?}\nHUNTS {:?}", wildlife.hunts);
        let needs = |kind: &str| -> Vec<Needs> {
            match kind {
                "gull" => wildlife.gulls.iter().map(|a| a.needs).collect(),
                "crab" => wildlife.crabs.iter().map(|a| a.needs).collect(),
                "finch" => wildlife.finches.iter().map(|a| a.needs).collect(),
                "deer" => wildlife.herd.iter().map(|a| a.needs).collect(),
                "butterfly" => wildlife.butterflies.iter().map(|a| a.needs).collect(),
                _ => wildlife.fish.iter().map(|a| a.needs).collect(),
            }
        };
        let kinds = ["gull", "crab", "finch", "deer", "butterfly", "fish"];
        for kind in kinds {
            let all = needs(kind);
            let list = |of: fn(&Needs) -> u32| all.iter().map(of).collect::<Vec<_>>();
            println!("NEEDS {kind} meals {:?} rests {:?} nights {:?} hunger {:.2?}", list(|n| n.meals), list(|n| n.rests), list(|n| n.nights), all.iter().map(|n| n.hunger).collect::<Vec<_>>());
        }
        for kind in kinds {
            for need in needs(kind) {
                assert!(need.meals > 0 && need.nights > 0, "{kind}: {need:?}");
            }
            assert!(needs(kind).iter().map(|need| need.rests).sum::<u32>() > 0, "no {kind} ever rested");
        }
        assert!(wildlife.hunts.0 > 0 && wildlife.hunts.1 > 0, "{:?}", wildlife.hunts);
        for deed in ["carrying off a crab", "asleep in its own bed", "singing from its favourite perch", "asleep in its burrow", "drinking from its favourite flower"] {
            assert!(deeds.contains(deed), "nobody was ever {deed}");
        }
        assert_eq!(wildlife.now, again.now);
        assert_eq!(wildlife.hunts, again.hunts);
    }

    #[test]
    fn the_nearest_animal_tells_what_it_does() {
        let mut wildlife = undisturbed(at_the_beach(), 2.0);
        let stag = wildlife.herd[0].at;
        let near = wildlife.nearest(stag).unwrap();
        assert!(near.kind == "stag" && near.distance < 0.01 && !near.doing.is_empty(), "{near:?}");
        wildlife.herd[0].life = Life::Gone(5.0);
        assert_ne!(wildlife.nearest(stag).unwrap().kind, "stag");
        assert!(Wildlife::default().nearest(stag).is_none());
    }

    fn blow_at(target: Vec3, from: Vec3) -> Blow {
        let forward = (target - from).normalized_or(BACK);
        Blow { origin: from, forward, side: forward.cross(UP).normalized_or(RIGHT), reach: 2.7, start: 0.0, spread: 1.25 }
    }

    #[test]
    fn a_blow_fells_exactly_what_it_passes_through() {
        let mut wildlife = undisturbed(at_the_beach(), 2.0);
        // Four gulls in the air around a swing at chest height.
        let origin = Vec3::new(0.0, 60.0, 0.0);
        for (index, place) in [(0, Vec3::new(0.0, 0.0, -2.0)), (1, Vec3::new(1.2, 0.02, -1.5)), (2, Vec3::new(0.0, 0.0, 2.0)), (3, Vec3::new(0.0, 0.0, -4.5)), (4, Vec3::new(0.3, 1.1, -1.8))] {
            wildlife.gulls[index].at = origin + place;
        }
        wildlife.herd[2].at = origin + Vec3::new(-1.6, -BARREL, -1.3);
        let blow = blow_at(origin - BACK, origin);
        assert_eq!(wildlife.strike(&blow, &[]), 3);
        let down: Vec<bool> = wildlife.gulls[..5].iter().map(|gull| !gull.life.well()).collect();
        assert_eq!(down, [true, true, false, false, false]);
        assert!(!wildlife.herd[2].life.well());
        // The same blow again finds nothing left to hit.
        assert_eq!(wildlife.strike(&blow, &[]), 0);
    }

    #[test]
    fn the_fallen_lie_still_vanish_and_are_replaced() {
        let start = island().start.0;
        let mut wildlife = undisturbed(start, 1.0);
        let at = wildlife.herd[1].body().at;
        assert!(wildlife.strike(&blow_at(at, at + UP * 0.3 + RIGHT * 1.5), &[]) >= 1);
        assert!(!wildlife.herd[1].life.well());
        run(&mut wildlife, 3.0, None);
        let lying = wildlife.herd[1].body();
        assert!(rotate(lying.turn, UP).y.abs() < 0.3 && lying.at.y - wildlife.herd[1].at.y < 0.25);
        assert!(wildlife.herd.iter().enumerate().all(|(index, deer)| index == 1 || !deer.life.well() || (deer.at - at).length() > 12.0), "the herd stayed");
        run(&mut wildlife, 5.0, None);
        assert!(matches!(wildlife.herd[1].life, Life::Gone(_)));
        run(&mut wildlife, 150.0, None);
        assert!(wildlife.herd[1].life.well());
        assert_sound(&wildlife);
    }

    #[test]
    fn running_through_them_hurts_nobody_and_mending_brings_them_back() {
        let world = island();
        let mut play = Play::new(world);
        play.update(TICK, &Controls::default(), world);
        let well = |play: &Play| {
            let animals = &play.wildlife;
            animals.gulls.iter().map(|a| a.life).chain(animals.crabs.iter().map(|a| a.life)).chain(animals.finches.iter().map(|a| a.life))
                .chain(animals.herd.iter().map(|a| a.life)).chain(animals.butterflies.iter().map(|a| a.life)).chain(animals.fish.iter().map(|a| a.life))
                .filter(|life| life.well()).count()
        };
        let all = GULLS + CRABS + FINCHES + HERD + BUTTERFLIES + FISH;
        assert_eq!(well(&play), all);
        for index in 0..240 {
            let place = play.wildlife.herd[index % HERD].at;
            play.player.position = place;
            play.player.velocity = RIGHT * 12.0;
            play.update(TICK, &Controls { forward: 1.0, sprint: true, ..Controls::default() }, world);
        }
        assert_eq!(well(&play), all);
        let target = play.wildlife.herd[0].body().at;
        play.wildlife.strike(&blow_at(target, target + UP * 0.4 + RIGHT * 1.4), &[]);
        assert!(well(&play) < all);
        play.restart(world);
        assert_eq!(well(&play), all);
    }

    #[test]
    fn there_is_room_for_the_animals_the_character_and_the_pieces() {
        let play = Play::new(island());
        let camera = Camera::looking_at(Vec3::ZERO, BACK, 60.0);
        let without = play.live(island(), &camera, 0.0, true).parts.len();
        assert!(without + SLOTS + crate::world::sunder::MAX_LOOSE_INSTANCES <= MAX_PARTS, "{without} + {SLOTS}");
        assert!(island().wildlife.now.len() <= SLOTS);
    }
}
