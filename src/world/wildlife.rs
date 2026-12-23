//! Animals of the island: seabirds, crabs and whatever else moves on its own.
//!
//! Each is a handful of rigid or bending surfel parts, like the character, and
//! nothing about them is special to the renderer. They think in fixed steps of
//! a sixtieth of a second and the pictures in between are blended, so the same
//! seed and time always give the same animals at any frame rate.
//!
//! Only the surroundings of the viewer are populated: a group left far behind
//! moves to the nearest fitting place that is out of sight. Animals keep out
//! of the player's way and never block it; the blade fells them.
//! They face -z; wings and limbs hang along -y from the joint they turn around.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::camera::Camera;
use super::collide::{Blow, Colliders};
use super::hero::{blend, capsule, compose, ellipsoid, from_frame, mix, quaternion, sculpt};
use super::noise::{smoothstep, Rng};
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

/// A felled animal lies still for this long, then turns into motes.
const REST: f32 = 6.0;
const DISSOLVE: f32 = 0.8;
/// Groups farther away than this look for a place closer to the viewer.
const RANGE: f32 = 230.0;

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
    if a.root != b.root || a.flags != b.flags || (to - from).length() > 3.0 {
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
}

impl Life {
    fn well(self) -> bool {
        self == Self::Well
    }

    /// 0 when well, rising to 1 as the body goes limp.
    fn limp(self) -> f32 {
        match self {
            Self::Fallen(t) => smoothstep(0.0, 0.5, t),
            _ => 0.0,
        }
    }

    /// Size of the body: it shrinks away as it dissolves.
    fn size(self) -> f32 {
        match self {
            Self::Well => 1.0,
            Self::Fallen(t) => smoothstep(REST + DISSOLVE, REST, t),
            Self::Gone(_) => 0.0,
        }
    }

    /// Advances one tick. True at the moment the body starts to dissolve.
    fn pass(&mut self, rng: &mut Rng) -> bool {
        match self {
            Self::Well => false,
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
    night: bool,
    winter: bool,
    wind: Vec3,
    time: f32,
}

impl Here<'_> {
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
    fn resettle(&self, sites: &[Vec3], now: Option<usize>, taken: &[usize], apart: f32, far: f32) -> Option<usize> {
        let focus = self.focus();
        let distance = |site: &Vec3| flat(*site - focus).length();
        if now.is_some_and(|now| sites.get(now).is_some_and(|site| distance(site) < RANGE)) {
            return None;
        }
        let limit = now.and_then(|now| sites.get(now)).map_or(f32::INFINITY, |site| distance(site) * 0.7);
        sites
            .iter()
            .enumerate()
            .filter(|(index, site)| {
                distance(site) < limit
                    && distance(site) > 14.0
                    && (now.is_none() || self.unseen(**site, far))
                    && taken.iter().all(|&other| other != *index && flat(sites[other] - **site).length() > apart)
            })
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
            .map(|(index, _)| index)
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
        }
        sites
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

/// Motes that drift apart from where an animal lay.
fn motes() -> Vec<SourceSurfel> {
    let mut rng = Rng::new(0x307E);
    (0..90)
        .map(|index| {
            let p = rng.direction() * rng.unit().powf(0.6) * 0.5;
            let color = mix([1.0, 0.45, 0.55], [1.0, 0.86, 0.6], (index % 5) as f32 / 4.0);
            SourceSurfel { closed: false, ..SourceSurfel::disc(p, rng.direction(), rng.range(0.007, 0.016), color, Material::Glow) }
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
const MANTLE: [f32; 3] = [0.33, 0.36, 0.41];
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
        let upper = capsule(p, Vec3::new(0.0, 0.0, -0.03), Vec3::new(0.0, -0.001, -0.077), 0.0115, 0.0068);
        upper.min(capsule(p, Vec3::new(0.0, -0.003, -0.075), Vec3::new(0.0, -0.011, -0.086), 0.0066, 0.003))
    };
    let shape = |p: Vec3| {
        let skull = ellipsoid(p, Vec3::new(0.0, 0.006, 0.0), Vec3::new(0.034, 0.036, 0.047));
        let neck = capsule(p, Vec3::new(0.0, -0.004, 0.014), Vec3::new(0.0, -0.085, 0.045), 0.03, 0.05);
        blend(skull, neck, 0.03).min(bill(p))
    };
    sculpt(shape, Vec3::new(0.0, -0.04, 0.0), 0.15, 0.0062, |p, _| {
        let eye = Vec3::new(p.x.abs() - 0.031, p.y - 0.013, p.z + 0.018).length();
        if bill(p) < 0.0015 {
            let spot = p.y < -0.004 && (-0.074..-0.058).contains(&p.z);
            (if spot { [0.62, 0.05, 0.02] } else { [0.8, 0.5, 0.06] }, Material::Solid, 0.0)
        } else if eye < 0.0075 {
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
        |_, c, upper| if !upper { WHITE } else if c > 0.86 { WHITE } else { mix(MANTLE, [0.27, 0.3, 0.35], smoothstep(0.45, 0.7, c)) },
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
}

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
}

impl Gull {
    fn hatch(index: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x6011 ^ (index as u64) << 20);
        Self {
            life: Life::Well,
            flock: index % FLOCKS,
            size: rng.range(0.93, 1.1),
            at: Vec3::ZERO,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            bank: 0.0,
            mode: Flight::Soar,
            timer: 0.0,
            spot: Vec3::ZERO,
            orbit: (rng.range(13.0, 34.0), rng.range(9.0, 24.0), if index % 3 == 0 { -1.0 } else { 1.0 }),
            effort: 0.0,
            beat: rng.unit() * TAU,
            fold: 0.0,
            gaze: 0.0,
            peck: 0.0,
            stride: 0.0,
            startled: None,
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
        let resting = here.night || self.rng.unit() < 0.45;
        if resting && self.choose_spot(here, home) {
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

    fn choose_spot(&mut self, here: &Here, home: usize) -> bool {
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

    fn step(&mut self, here: &Here, home: usize) -> bool {
        let dissolving = self.life.pass(&mut self.rng);
        match self.life {
            Life::Well => {}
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
            if let Some(from) = here.danger(self.at, wary) {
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
            }
        }
        if standing {
            self.stand(here);
        } else {
            self.fly(here, home);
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
            self.at = Vec3::new(from.x, from.y.max(here.terrain.height(from.x, from.z) + 25.0), from.z);
            self.velocity = -away * CRUISE;
            self.yaw = yaw_of(self.velocity);
            (self.mode, self.fold, self.bank, self.pitch) = (Flight::Soar, 0.0, 0.0, 0.0);
            self.timer = self.rng.range(40.0, 90.0);
        }
    }

    fn fly(&mut self, here: &Here, home: usize) {
        // The ground ahead decides how high it has to be.
        let ahead = self.at + flat(self.velocity) * 1.6;
        let ground = |p: Vec3| {
            let trees = if here.terrain.map(p.x, p.z)[2] > 0.1 { 16.0 } else { 0.0 };
            here.terrain.height(p.x, p.z).max(0.0) + trees
        };
        let floor = ground(self.at).max(ground(ahead));
        let mut agile = 1.3;
        let mut beating: f32 = 0.0;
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
                    self.timer = self.rng.range(25.0, 60.0);
                }
            }
            Flight::Land => {
                let to = self.spot + UP * (PERCH * self.size) - self.at;
                let level = flat(to).length();
                if to.length() < 0.06 {
                    self.at = self.at + to;
                    self.velocity = Vec3::ZERO;
                    self.mode = Flight::Stand;
                    self.timer = self.rng.range(25.0, 70.0);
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
                if (self.timer <= 0.0 || here.night) && distance < self.orbit.0 + 30.0 {
                    self.timer = self.rng.range(20.0, 50.0);
                    if (here.night || self.rng.unit() < 0.6) && self.choose_spot(here, home) {
                        self.mode = Flight::Land;
                    }
                }
            }
        }
        let mut change = (wanted - self.velocity) * ease(agile);
        // Birds bank into turns; they do not swerve.
        change = change * (11.0 * TICK / change.length().max(1.0e-6)).min(1.0);
        self.velocity = self.velocity + change;
        self.at = self.at + self.velocity * TICK;
        let lowest = here.ground(self.at).max(0.0) + PERCH * self.size;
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
        self.fold += (0.0 - self.fold) * ease(9.0);
        self.beat = (self.beat + TICK * TAU * (2.2 + 1.3 * self.effort)).rem_euclid(TAU);
        self.peck *= 1.0 - ease(8.0);
        self.gaze *= 1.0 - ease(4.0);
    }

    fn stand(&mut self, here: &Here) {
        self.fold += (1.0 - self.fold) * ease(6.0);
        self.effort *= 1.0 - ease(6.0);
        self.bank *= 1.0 - ease(8.0);
        self.pitch *= 1.0 - ease(6.0);
        // Look about, take a few steps, pick something up.
        let mood = (here.time * 0.11 + self.orbit.0 * 3.0).sin();
        let glance = ((here.time * 0.7 + self.orbit.1).sin() * 2.0).clamp(-1.0, 1.0) * 0.8;
        self.gaze += (if here.night { 0.0 } else { glance } - self.gaze) * ease(3.0);
        let walking = mood > 0.72 && !here.night;
        let pecking = (0.45..0.6).contains(&mood) && !here.night;
        let dip = if pecking { (0.5 + 0.5 * (here.time * 5.0).sin()).powi(2) } else { 0.0 };
        self.peck += (dip - self.peck) * ease(12.0);
        let pace = if walking { 0.32 } else { 0.0 };
        self.velocity = self.velocity + (toward(self.yaw, 0.0) * pace - self.velocity) * ease(5.0);
        let speed = self.velocity.length();
        self.stride = (self.stride + speed * TICK / 0.17 * TAU).rem_euclid(TAU);
        let next = self.at + self.velocity * TICK;
        if walking {
            let probe = next + toward(self.yaw, 0.0) * 0.5;
            if here.standable(probe, 0.25, 0.5, 2.7, 0.35) {
                (self.at.x, self.at.z) = (next.x, next.z);
                self.yaw += 0.35 * TICK * (here.time * 0.5 + self.orbit.0).sin();
            } else {
                self.yaw += 1.2 * TICK;
            }
        }
        let wanted = here.ground(self.at) + PERCH * self.size;
        self.at.y += (wanted - self.at.y) * ease(12.0);
        if self.timer <= 0.0 && !here.night {
            self.timer = self.rng.range(10.0, 40.0);
            if self.rng.unit() < 0.5 {
                self.velocity = toward(self.yaw, 0.0) * 1.4 + UP * 2.4;
                self.mode = Flight::Soar;
                self.timer = self.rng.range(30.0, 80.0);
            }
        }
    }

    fn pose(&self, roots: &[u32], out: &mut Vec<Instance>) {
        let limp = self.life.limp();
        let body = Frame { at: self.at, turn: attitude(self.yaw, self.pitch, self.bank), scale: self.size * self.life.size() };
        let hidden = if self.life.size() <= 0.0 { Instance::HIDDEN } else { 0 };
        let start = out.len();
        out.push(body.part(roots[0], Vec3::ZERO, [0.0, 0.0, 0.0, 1.0]));
        let upright = self.fold * (1.0 - limp);
        let low = self.peck * upright;
        let neck = Vec3::new(0.0, 0.03, -0.215).lerp(Vec3::new(0.0, 0.118, -0.175), upright).lerp(Vec3::new(0.0, -0.04, -0.235), low);
        let droop = -1.0 * low - 0.7 * limp;
        let turn = compose(quaternion(UP, -self.gaze * (1.0 - low)), quaternion(RIGHT, droop));
        out.push(body.part(roots[1], neck, turn));
        // A stroke rolls from the shoulder out to the tip.
        let (stroke, trail) = (self.beat.sin(), (self.beat - 1.05).sin());
        let work = self.effort * (1.0 - limp);
        let lift = 0.13 + 0.62 * work * stroke - 0.5 * limp;
        let flex = lift - 0.24 + 0.1 * work + 0.52 * work * trail;
        let curl = -0.9 + 2.4 * work * -(self.beat - 0.5).cos() + if self.mode == Flight::Soar { 0.35 * self.bank.abs() } else { 0.0 };
        for (index, side) in [(0, 1.0), (1, -1.0)] {
            let shoulder = Vec3::new(0.042 * side, 0.034, -0.055);
            let open = |angle: f32, sweep: f32| Vec3::new(side * angle.cos() * sweep.cos(), angle.sin(), sweep.sin());
            let over = |angle: f32| Vec3::new(-side * angle.sin(), angle.cos(), 0.0);
            let f = smoothstep(0.0, 1.0, self.fold);
            let arm = open(lift, -0.16 + 0.1 * work).lerp(Vec3::new(side * 0.12, -0.1, 1.0), f).normalized_or(BACK);
            let arm_top = over(lift).lerp(Vec3::new(side, 0.62, 0.0), f);
            let wrist = (shoulder + arm * ARM).lerp(shoulder + Vec3::new(side * 0.03, 0.012, 0.0), f);
            let hand = open(flex, 0.2 - 0.25 * work * stroke.max(0.0) + 0.1).lerp(Vec3::new(-side * 0.085, -0.02, 1.0), f).normalized_or(BACK);
            let hand_top = over(flex).lerp(Vec3::new(side, 0.8, 0.0), f);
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
            let swing = -1.45 * (1.0 - down) - self.pitch * down + step;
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

// ---------------------------------------------------------------- everything

const PUFFS: usize = 6;
const PUFF_LIFE: f32 = 3.6;
/// Instances the animals take every frame, whether present or not.
pub const SLOTS: usize = PUFFS + GULLS * GULL_PARTS;

#[derive(Clone, Copy, Debug)]
struct Puff {
    at: Vec3,
    age: f32,
    size: f32,
}

/// Takes a free slot for a new cloud of motes, or the oldest one's.
fn release(puffs: &mut [Option<Puff>; PUFFS], at: Vec3, size: f32) {
    let age = |slot: &Option<Puff>| slot.map_or(f32::INFINITY, |puff| puff.age);
    if let Some(slot) = puffs.iter_mut().max_by(|a, b| age(a).total_cmp(&age(b))) {
        *slot = Some(Puff { at, age: 0.0, size });
    }
}

/// Root clusters of everything the animals are made of.
#[derive(Debug, Default)]
struct Roots {
    motes: u32,
    gull: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Wildlife {
    roots: Arc<Roots>,
    sites: Arc<Sites>,
    gulls: Vec<Gull>,
    /// Which beach each flock keeps to.
    flocks: [Option<usize>; FLOCKS],
    puffs: [Option<Puff>; PUFFS],
    clock: f32,
    /// Time not yet lived through, less than a tick.
    lag: f32,
    eye: Option<Camera>,
    night: bool,
    winter: bool,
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
            ("motes", motes),
            ("gull", gull_body),
            ("gull head", gull_head),
            ("gull arm", || gull_arm(1.0)),
            ("gull arm", || gull_arm(-1.0)),
            ("gull hand", || gull_hand(1.0)),
            ("gull hand", || gull_hand(-1.0)),
            ("gull leg", gull_leg),
        ];
        let made = parallel_map(&jobs, |(name, make)| SurfelAsset::build(name, make()));
        let roots: Vec<u32> = made.iter().map(|asset| world.add_asset(asset)).collect();
        let sites = Sites::survey(world, seed);
        if let Some(beach) = sites.beaches.iter().min_by(|a, b| (**a - world.start.0).length().total_cmp(&(**b - world.start.0).length())) {
            println!("  gulls rest at={:.1},{:.1},{:.1}", beach.x, beach.y, beach.z);
        }
        Self {
            roots: Arc::new(Roots { motes: roots[0], gull: roots[1..8].to_vec() }),
            gulls: (0..GULLS).map(|index| Gull::hatch(index, seed)).collect(),
            sites: Arc::new(sites),
            ..Self::default()
        }
    }

    /// What the animals can tell about the hour, the weather and the viewer.
    pub fn sense(&mut self, environment: &Environment, eye: &Camera) {
        self.eye = Some(*eye);
        self.night = !(5.6..18.7).contains(&environment.hour.rem_euclid(24.0));
        self.winter = (1.55..2.7).contains(&environment.season.rem_euclid(4.0));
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
            night: self.night, winter: self.winter, wind: self.wind, time: self.clock,
        };
        for flock in 0..FLOCKS {
            let home = self.flocks[flock];
            let away = self.gulls.iter().filter(|gull| gull.flock == flock && gull.life.well()).all(|gull| here.unseen(gull.at, 170.0));
            if home.is_some() && !away {
                continue;
            }
            let taken: Vec<usize> = (0..FLOCKS).filter(|&other| other != flock).filter_map(|other| self.flocks[other]).collect();
            if let Some(site) = here.resettle(&sites.beaches, home, &taken, 60.0, 190.0) {
                self.flocks[flock] = Some(site);
                for gull in self.gulls.iter_mut().filter(|gull| gull.flock == flock && gull.life.well()) {
                    gull.place(&here, site);
                }
            }
        }
        for gull in &mut self.gulls {
            let Some(home) = self.flocks[gull.flock] else { continue };
            if gull.step(&here, home) {
                release(&mut self.puffs, gull.at, 0.9);
            }
        }
        for puff in self.puffs.iter_mut().flatten() {
            puff.age += TICK;
            puff.at = puff.at + (here.wind * 0.9 + UP * (0.5 - 0.1 * puff.age)) * TICK;
        }
        for slot in &mut self.puffs {
            *slot = slot.filter(|puff| puff.age < PUFF_LIFE);
        }
    }

    fn pose(&self) -> Vec<Instance> {
        let mut out = Vec::with_capacity(SLOTS);
        for puff in &self.puffs {
            out.push(match puff {
                Some(puff) => {
                    let t = puff.age / PUFF_LIFE;
                    let opacity = (smoothstep(0.0, 0.08, t) * smoothstep(1.0, 0.35, t) * 230.0) as u32;
                    let spread = puff.size * (0.3 + 1.1 * (1.0 - (1.0 - t).powi(3)));
                    Instance {
                        flags: Instance::MOVING | Instance::GHOST | opacity << Instance::SHAKE_SHIFT,
                        ..moving(self.roots.motes, puff.at + UP * 0.1, quaternion(UP, puff.age * 0.5), spread)
                    }
                }
                None => Instance { flags: Instance::HIDDEN, ..Instance::default() },
            });
        }
        for gull in &self.gulls {
            gull.pose(&self.roots.gull, &mut out);
        }
        out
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
        for gull in self.gulls.iter_mut().filter(|gull| gull.life.well()) {
            if gull.touched(blow) {
                gull.fell(blow);
                self.alarms.push((gull.at, 30.0));
                felled += 1;
            }
        }
        self.alarms.extend(bites.iter().map(|bite| (*bite, 22.0)));
        self.alarms.push((blow.origin, 9.0));
        felled
    }
}
