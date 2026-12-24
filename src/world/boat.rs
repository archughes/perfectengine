//! The rowing boat: pushed over the sand, floated on the waves, climbed into
//! and rowed. It is built in doodads.rs and moves as parts, like the character.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::SurfelAsset;
use super::camera::Camera;
use super::collide::Colliders;
use super::hero::{compose, from_frame, quaternion, Act};
use super::noise::smoothstep;
use super::player::{self, Controls, Gait, Player};
use super::scatter::{rotate, unrotate, Instance};
use super::scenes::World;
use super::terrain::{lattice_noise, shader_hash, Terrain};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// Half the hull's length.
pub(super) const HALF: f32 = 1.75;
/// From the handle's end of an oar to where it rests on the gunwale.
pub(super) const OAR_INBOARD: f32 = 0.68;
/// How deep the keel lies when afloat with nobody to weigh it down.
const DRAUGHT: f32 = 0.17;
/// Friction of the keel on sand.
const GRIP: f32 = 0.42;
const GRAVITY: f32 = 9.81;
/// Seconds to climb in or out.
const CLIMB: f32 = 1.1;
const THROWN: f32 = 0.9;
/// Share of a stroke with the blades in the water.
const DRIVE: f32 = 0.42;
/// Where the oars turn (port side; starboard mirrors it).
const PIVOT: Vec3 = Vec3::new(0.69, 0.575, -0.12);
/// Where her hips rest on the middle thwart. She faces the stern.
const SEAT: Vec3 = Vec3::new(0.0, 0.49, 0.2);
/// Probes of the hull: bow, stern, port, starboard, middle.
const PROBES: [(f32, f32); 5] = [(0.0, 1.3), (0.0, -1.3), (0.5, 0.1), (-0.5, 0.1), (0.0, 0.0)];

/// Half the hull's width at the gunwale, `z` metres forward of amidships.
pub(super) fn width(z: f32) -> f32 {
    0.68 * (1.0 - (z / HALF).abs().powf(2.3)).max(0.0).powf(0.75) * if z < -1.3 { 1.1 } else { 1.0 }
}

pub(super) fn keel(z: f32) -> f32 {
    0.13 * (z / HALF).powi(4)
}

pub(super) fn sheer(z: f32) -> f32 {
    0.52 + 0.2 * (z / HALF).powi(2)
}

// ------------------------------------------------------------------ the water

/// `swell` in common.wesl: the height of the long waves. `wind` is the
/// heading's cosine and sine, the strength, and the time.
pub fn swell(x: f32, z: f32, spacing: f32, wind: [f32; 4]) -> f32 {
    let force = 0.35 + 0.9 * wind[2];
    let mut sum = 0.0;
    let (mut hx, mut hz) = (wind[0], wind[1]);
    let (mut number, mut height) = (0.19f32, 0.2 * force);
    for i in 0..4 {
        let wavelength = TAU / number;
        let fade = 1.0 - smoothstep(wavelength * 0.2, wavelength * 0.5, spacing);
        if fade <= 0.0 {
            break;
        }
        let bend = 1.4 * ((x * -hz + z * hx) * number * 0.41 + i as f32 * 2.9).sin();
        let phase = (x * hx + z * hz) * number - wind[3] * (GRAVITY * number).sqrt() + i as f32 * 1.7 + bend;
        let crest = 0.5 + 0.5 * phase.sin();
        sum += height * (crest * crest * 2.0 - 0.75) * fade;
        (hx, hz) = (0.76 * hx - 0.65 * hz, 0.65 * hx + 0.76 * hz);
        if i == 1 {
            (hx, hz) = (hz, -hx);
        }
        number *= 1.83;
        height *= 0.56;
    }
    sum
}

/// The height part of `open_sheet` in scene.wesl, above still water at `level`.
/// `bed` is the ground there with its slope. Tide pools are left out.
pub fn sheet(x: f32, z: f32, spacing: f32, level: f32, wind: [f32; 4], bed: (f32, f32, f32)) -> f32 {
    surf(x, z, spacing, level, wind, bed).0
}

/// The sheet's height, and how much of it is a breaking front.
fn surf(x: f32, z: f32, spacing: f32, level: f32, wind: [f32; 4], bed: (f32, f32, f32)) -> (f32, f32) {
    let mut height = swell(x, z, spacing, wind);
    let depth = level - bed.0;
    if spacing > 2.5 || !(-1.5..=7.0).contains(&depth) {
        return (height, 0.0);
    }
    let near = (1.0 - smoothstep(5.0, 7.0, depth)) * (1.0 - smoothstep(1.2, 2.5, spacing));
    let slope = bed.1.hypot(bed.2).max(1.0e-3);
    let exposure = 0.3 + 0.7 * smoothstep(-0.6, 0.7, (bed.1 * wind[0] + bed.2 * wind[1]) / slope);
    let turns = wind[3] / 7.5 + depth.max(0.0).sqrt() * 0.9 + 0.5 * lattice_noise(x * 0.013, z * 0.013, 170).0;
    let number = turns.floor();
    let phase = turns - number - 0.5;
    let own = (shader_hash((number as i32 as u32).wrapping_add(77)) >> 8) as f32 / 16_777_216.0;
    let force = exposure * (0.2 + 0.95 * wind[2]) * (0.45 + 0.85 * own * own) * (0.16 / slope + 0.25).min(1.0);
    let wanted = 1.1 * force * (1.0 - smoothstep(2.4, 6.0, depth)) + 0.05 * force;
    let room = 0.72 * depth.max(0.0) + 0.07;
    let wave = wanted.min(room) * near;
    let front = (-phase * phase * if phase < 0.0 { 210.0 } else { 38.0 }).exp();
    height *= 1.0 + (0.3 + 0.7 * smoothstep(-0.2, 3.0, depth) - 1.0) * near;
    height += wave * (front - 0.22);
    let swash = 0.5 + 0.5 * (TAU * (phase + 0.08)).cos();
    (height + near * force * 0.3 * swash * (1.0 - smoothstep(0.0, 0.7, depth)), wave * front)
}

/// Broken water that can throw a boat: its height, and the way it travels.
/// Surf runs up the slope of the bed; offshore a gale's crests run downwind.
fn breaker(x: f32, z: f32, level: f32, wind: [f32; 4], bed: (f32, f32, f32)) -> (f32, Vec3) {
    let front = surf(x, z, 0.1, level, wind, bed).1;
    let crest = swell(x, z, 0.1, wind) / (0.2 * (0.35 + 0.9 * wind[2]));
    let cap = 1.3 * smoothstep(0.9, 1.8, wind[2]) * smoothstep(0.3, 0.9, crest);
    let slope = bed.1.hypot(bed.2);
    if front > cap && slope > 1.0e-4 {
        (front, Vec3::new(bed.1, 0.0, bed.2) / slope)
    } else {
        (cap, Vec3::new(wind[0], 0.0, wind[1]))
    }
}

/// The righting arm at `heel` from the water's own slope: it grows, peaks near
/// 39 degrees, is gone at 65, and past that pulls on over to bottom up.
fn righting_arm(heel: f32) -> f32 {
    const GONE: f32 = 1.13;
    let a = heel.abs();
    heel.signum() * if a < GONE { a * (1.0 - (a / GONE).powf(2.4)) } else { -0.3 * (PI * (a - GONE) / (PI - GONE)).sin() }
}

// ------------------------------------------------------------------- the boat

/// Ground height and slope at a point.
pub type Ground<'a> = &'a dyn Fn(f32, f32) -> (f32, f32, f32);

/// How she sits, for the character to be posed by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seat {
    pub hips: Vec3,
    pub turn: [f32; 4],
    /// Forward lean of the back.
    pub lean: f32,
    /// Where her left and right hands and ankles go.
    pub hands: [Vec3; 2],
    pub feet: [Vec3; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Crew {
    Ashore,
    Boarding { t: f32, from: Vec3, heading: f32 },
    Rowing,
    Leaving { t: f32, to: Vec3, swim: bool },
    /// Flung out as it goes over.
    Thrown { t: f32, from: Vec3, to: Vec3 },
}

#[derive(Clone, Copy, Debug)]
pub struct Boat {
    /// Assets: hull, oar, mooring line, stake.
    roots: [u32; 4],
    stowed: [(Vec3, Vec3); 2],
    /// The site it was beached at, and its turn: the stake stays there.
    site: (Vec3, f32),
    stake: Vec3,
    tether: f32,
    /// The keel amidships.
    pub position: Vec3,
    /// Compass heading of the bow.
    pub heading: f32,
    pitch: f32,
    roll: f32,
    pub velocity: Vec3,
    spin: f32,
    rates: (f32, f32),
    /// 0 aground, 1 floating free.
    pub afloat: f32,
    /// Untouched, and lying exactly as it was left.
    resting: bool,
    cast_off: bool,
    shoved: (Vec3, f32),
    /// Where in the stroke, how hard each oar pulls and which way.
    phase: f32,
    pull: [f32; 2],
    way: [f32; 2],
    hard: f32,
    /// 0 oars stowed, 1 in her hands.
    manned: f32,
    splash: f32,
    crew: Crew,
    /// Water shipped, 0 to 1.
    pub bilge: f32,
    /// Gone over: bottom up until someone rights it.
    pub over: bool,
    righting: bool,
    /// Her own weight, thrown against the roll.
    counter: f32,
    /// Water coming over the side just now.
    slop: f32,
    /// Where the oars drift once it has gone over, and how far they have left.
    adrift: [Vec3; 2],
    loose: f32,
    /// Cut to pieces: see wreck.rs.
    pub wrecked: bool,
    /// Wind heading (cosine, sine), strength, and the time the waves run by.
    pub weather: [f32; 4],
}

/// Spherical enough for turns that are small or only seen in passing.
fn blend(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let sign = if (0..4).map(|i| a[i] * b[i]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
    let q: [f32; 4] = std::array::from_fn(|i| a[i] + (b[i] * sign - a[i]) * t);
    let length = q.iter().map(|c| c * c).sum::<f32>().sqrt().max(1.0e-6);
    q.map(|c| c / length)
}

fn wrap(angle: f32) -> f32 {
    (angle + PI).rem_euclid(TAU) - PI
}

impl Boat {
    /// Takes the boat over from the planner, lying at `at` turned by `yaw`.
    pub fn moor(world: &mut World, at: Vec3, yaw: f32) -> Self {
        let turn = quaternion(UP, yaw);
        let base = world.terrain.surface(at.x, at.z).0;
        let terrain = &world.terrain;
        let ground = |x: f32, z: f32| {
            let p = at + rotate(turn, Vec3::new(x, 0.0, z));
            terrain.surface(p.x, p.z).0 - base
        };
        let parts = super::doodads::boat_parts(&ground);
        let roots = [("boat hull", parts.hull), ("boat oar", parts.oar), ("boat line", parts.line), ("boat stake", parts.stake)]
            .map(|(name, surfels)| world.add_asset(&SurfelAsset::build(name, surfels)));
        let (level, pitch, roll) = parts.lie;
        let mut boat = Self::beached(at + UP * level, PI - yaw, pitch, roll);
        (boat.roots, boat.stowed, boat.site, boat.stake) = (roots, parts.stowed, (at, yaw), parts.stake_at);
        boat.tether = boat.tethered_length() + 0.3;
        boat
    }

    fn beached(position: Vec3, heading: f32, pitch: f32, roll: f32) -> Self {
        Self {
            roots: [0; 4],
            stowed: [(Vec3::new(-0.2, 0.43, -0.5), Z), (Vec3::new(0.2, 0.43, -0.5), Z)],
            site: (position, PI - heading),
            stake: Vec3::new(0.55, 0.0, 2.9),
            tether: 1.6,
            position,
            heading,
            pitch,
            roll,
            velocity: Vec3::ZERO,
            spin: 0.0,
            rates: (0.0, 0.0),
            afloat: 0.0,
            resting: true,
            cast_off: false,
            shoved: (Vec3::ZERO, 0.0),
            phase: 0.0,
            pull: [0.0; 2],
            way: [1.0; 2],
            hard: 0.0,
            manned: 0.0,
            splash: 0.0,
            crew: Crew::Ashore,
            bilge: 0.0,
            over: false,
            righting: false,
            counter: 0.0,
            slop: 0.0,
            adrift: [position; 2],
            loose: 0.0,
            wrecked: false,
            weather: [0.765, 0.644, 0.45, 0.0],
        }
    }

    fn tethered_length(&self) -> f32 {
        let gap = self.world(Vec3::new(0.0, 0.5, HALF)) - (self.site.0 + rotate(quaternion(UP, self.site.1), self.stake));
        gap.x.hypot(gap.z)
    }

    pub fn turn(&self) -> [f32; 4] {
        compose(quaternion(UP, PI - self.heading), compose(quaternion(X, -self.pitch), quaternion(Z, self.roll)))
    }

    pub fn world(&self, local: Vec3) -> Vec3 {
        self.position + rotate(self.turn(), local)
    }

    #[cfg(test)]
    fn local(&self, p: Vec3) -> Vec3 {
        unrotate(self.turn(), p - self.position)
    }

    fn forward(&self) -> Vec3 {
        Vec3::new(self.heading.sin(), 0.0, -self.heading.cos())
    }

    /// Whether she is in it, or getting in or out.
    pub fn occupied(&self) -> bool {
        self.crew != Crew::Ashore
    }

    /// She is suddenly somewhere else.
    pub fn abandon(&mut self) {
        self.crew = Crew::Ashore;
    }

    pub fn rowing(&self) -> bool {
        self.crew == Crew::Rowing
    }

    /// Sets it afloat along the shore where the sea is `depth` deep, for the
    /// studies and tests.
    pub fn launch(&mut self, terrain: &Terrain, level: f32, depth: f32) {
        // Straight down the beach from where it lay, however the sand ripples.
        let (_, gx, gz) = terrain.sample(self.site.0.x, self.site.0.z);
        let down = -Vec3::new(gx, 0.0, gz).normalized_or(Z);
        let mut at = self.site.0;
        for _ in 0..600 {
            if level - terrain.height(at.x, at.z) >= depth {
                break;
            }
            at = at + down * 0.25;
        }
        let (_, gx, gz) = terrain.sample(at.x, at.z);
        self.position = Vec3::new(at.x, level - DRAUGHT, at.z);
        self.heading = gx.atan2(-gz).rem_euclid(TAU) + FRAC_PI_2;
        (self.velocity, self.spin, self.afloat) = (Vec3::ZERO, 0.0, 1.0);
        (self.resting, self.cast_off) = (false, true);
    }

    /// Sits her on the thwart, oars in hand.
    pub fn man(&mut self) {
        (self.crew, self.manned) = (Crew::Rowing, 1.0);
    }

    /// The hull and oar assets, for the wreck to draw.
    pub(super) fn roots(&self) -> [u32; 2] {
        [self.roots[0], self.roots[1]]
    }

    /// Cut: from now on wreck.rs has the hull and oars, and she is out.
    pub(super) fn wreck(&mut self) {
        if matches!(self.crew, Crew::Rowing | Crew::Boarding { .. }) {
            let beside = self.world(Vec3::new(1.4, 0.0, 0.2));
            let from = self.world(SEAT) - UP * 0.4;
            self.crew = Crew::Thrown { t: 0.0, from, to: Vec3::new(beside.x, self.position.y - 1.0, beside.z) };
        }
        (self.wrecked, self.cast_off, self.velocity) = (true, true, Vec3::ZERO);
        (self.pull, self.splash, self.slop) = ([0.0; 2], 0.0, 0.0);
    }

    /// Roll, positive with the port side up.
    pub fn heel(&self) -> f32 {
        self.roll
    }

    /// Whether she could climb in from where she is.
    pub fn within_reach(&self, player: &Player) -> bool {
        let local = unrotate(quaternion(UP, PI - self.heading), player.position - self.position);
        let away = (local.x.abs() - width(local.z.clamp(-1.4, 1.4))).max(local.z.abs() - HALF).max(0.0);
        !self.occupied() && !self.wrecked && !player.flying && away < 1.1 && local.y.abs() < 1.8
    }

    /// Climbs in from beside it, or out again. False if neither was possible.
    pub fn board(&mut self, player: &Player, ground: Ground, colliders: &Colliders) -> bool {
        match self.crew {
            Crew::Ashore if self.over && self.within_reach(player) => {
                (self.righting, self.resting) = (true, false);
                true
            }
            Crew::Ashore if self.within_reach(player) => {
                self.crew = Crew::Boarding { t: 0.0, from: player.position, heading: player.heading };
                (self.resting, self.cast_off) = (false, true);
                true
            }
            Crew::Rowing => {
                let (to, swim) = self.landing(ground, colliders, player.sea);
                self.crew = Crew::Leaving { t: 0.0, to, swim };
                (self.pull, self.phase) = ([0.0; 2], 0.0);
                true
            }
            Crew::Ashore => false,
            _ => true,
        }
    }

    /// Where to step out to: dry or shallow ground beside the boat, else near
    /// it, else into the water alongside.
    fn landing(&self, ground: Ground, colliders: &Colliders, level: f32) -> (Vec3, bool) {
        let flat = quaternion(UP, PI - self.heading);
        let at = |x: f32, z: f32| {
            let p = self.position + rotate(flat, Vec3::new(x, 0.0, z));
            Vec3::new(p.x, ground(p.x, p.z).0, p.z)
        };
        let dry = |p: &Vec3| p.y > level - 0.7 && colliders.touch(*p + UP * 0.9, player::RADIUS).is_none();
        // The higher side first.
        let beside = |ring: f32| {
            let mut spots: Vec<Vec3> = [0.2f32, -0.7, 0.9]
                .into_iter()
                .flat_map(|z| [at(width(z) + ring, z), at(-width(z) - ring, z)])
                .chain([at(0.0, HALF + ring), at(0.0, -HALF - ring)])
                .filter(dry)
                .collect();
            spots.sort_by(|a, b| b.y.total_cmp(&a.y));
            spots.first().copied()
        };
        if let Some(spot) = [0.5, 1.1, 2.0, 3.0].into_iter().find_map(beside) {
            return (spot, false);
        }
        let p = at(width(0.2) + 0.6, 0.2);
        (Vec3::new(p.x, level - 1.15, p.z), true)
    }

    /// One frame: her hands on it, the water under it, and her in it. Returns
    /// the act the character should be posed in, if the boat decides that.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self, dt: f32, player: &mut Player, controls: &Controls, view: &Camera,
        terrain: &Terrain, colliders: &Colliders, idle: bool,
    ) -> Option<Act> {
        let ground = |x: f32, z: f32| terrain.surface(x, z);
        self.step(dt, player, controls, view, &ground, colliders, idle)
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self, dt: f32, player: &mut Player, controls: &Controls, view: &Camera,
        ground: Ground, colliders: &Colliders, idle: bool,
    ) -> Option<Act> {
        if dt <= 0.0 {
            return None;
        }
        self.weather[3] += dt;
        // Taking off leaves the boat behind.
        if player.flying {
            self.crew = Crew::Ashore;
        }
        if self.wrecked {
            return self.crew_act(dt, player);
        }
        let shove = if self.crew == Crew::Ashore { self.meet(player, controls, view, idle) } else { None };
        let input = if self.crew == Crew::Rowing { *controls } else { Controls::default() };
        self.stroke(dt, &input);
        self.drift(dt, player.sea, ground, colliders);
        if self.over && matches!(self.crew, Crew::Rowing | Crew::Boarding { .. }) {
            // Out on the side that went down.
            let flat = quaternion(UP, PI - self.heading);
            let side = if self.roll > 0.0 { -1.0 } else { 1.0 };
            let p = self.position + rotate(flat, Vec3::new(side * 1.9, 0.0, 0.3));
            let to = Vec3::new(p.x, ground(p.x, p.z).0.max(player.sea - 1.15), p.z);
            self.crew = Crew::Thrown { t: 0.0, from: player.position + UP * 0.3, to };
        }
        let manned = match self.crew {
            Crew::Boarding { t, .. } => smoothstep(0.4, 1.0, t / CLIMB),
            Crew::Rowing => 1.0,
            _ => 0.0,
        };
        self.manned += (manned - self.manned) * (1.0 - (-8.0 * dt).exp());
        self.crew_act(dt, player).or(shove)
    }

    /// Keeps her out of the hull, and pushes it if that is where she is going.
    fn meet(&mut self, player: &mut Player, controls: &Controls, view: &Camera, idle: bool) -> Option<Act> {
        let flat = quaternion(UP, PI - self.heading);
        let local = unrotate(flat, player.position - self.position);
        let radius = player::RADIUS;
        let beside = width(local.z.clamp(-1.45, 1.45)) + radius - local.x.abs();
        let ahead = HALF + radius - local.z.abs();
        let over = beside.min(ahead);
        if over < -0.1 || local.y > 0.7 || local.y < -1.6 {
            return None;
        }
        let out = if beside < ahead { X * local.x.signum() } else { Z * local.z.signum() };
        let normal = rotate(flat, out);
        if over > 0.0 {
            player.position = player.position + normal * over;
            player.velocity = player.velocity - normal * player.velocity.dot(normal).min(0.0);
        }
        let (right, _, _) = view.basis();
        let level = Vec3::new(view.yaw.sin(), 0.0, -view.yaw.cos());
        let wish = right * controls.right + level * controls.forward;
        let wish = wish.normalized_or(Vec3::ZERO);
        if !idle || wish.dot(-normal) < 0.35 || !matches!(player.gait, Gait::Ground | Gait::Swim) {
            return None;
        }
        let along = (wish * 0.6 - normal * 0.4).normalized_or(-normal);
        let strength = if player.gait == Gait::Swim { 0.4 } else { 1.0 };
        self.shove(player.position - normal * radius, along, strength * if controls.sprint { 1.4 } else { 1.0 });
        let going = Vec3::new(self.velocity.x, 0.0, self.velocity.z);
        (player.velocity.x, player.velocity.z) = (going.x, going.z);
        player.heading = (-normal.x).atan2(normal.z).rem_euclid(TAU);
        player.surge = 0.0;
        // Both hands on the gunwale, or on the post at either end.
        let z = local.z.clamp(-1.35, 1.35);
        let hands = if beside < ahead {
            [z - 0.2, z + 0.2].map(|z| Vec3::new(local.x.signum() * (width(z) - 0.02), sheer(z) + 0.03, z))
        } else {
            let z = local.z.signum() * 1.5;
            [-1.0, 1.0].map(|side| Vec3::new(side * (width(z) - 0.02), sheer(z) + 0.03, z))
        };
        let mut hands = hands.map(|p| self.world(p));
        let her_right = Vec3::new(player.heading.cos(), 0.0, player.heading.sin());
        if (hands[0] - hands[1]).dot(her_right) > 0.0 {
            hands.swap(0, 1);
        }
        Some(Act::Shove { hands })
    }

    /// A push at `point` towards `along`, to take effect this frame.
    pub fn shove(&mut self, point: Vec3, along: Vec3, strength: f32) {
        let speed = self.velocity.dot(along);
        let push = along * (8.5 * strength.min(1.0) * (1.0 - speed / (1.4 * strength.max(1.0))).clamp(0.0, 1.0));
        let arm = point - self.position;
        self.shoved = (push, (arm.x * push.z - arm.z * push.x) * 0.3);
        (self.resting, self.cast_off) = (false, true);
    }

    /// Advances the oars: W pulls, S backs water, A and D turn.
    fn stroke(&mut self, dt: f32, controls: &Controls) {
        // Starboard (her left hand) first, then port.
        let wanted = [controls.forward - controls.right, controls.forward + controls.right].map(|w| w.clamp(-1.0, 1.0));
        let working = wanted.iter().any(|w| *w != 0.0);
        self.hard += (f32::from(controls.sprint) - self.hard) * (1.0 - (-4.0 * dt).exp());
        let before = self.phase;
        if working || self.phase > 0.0 {
            self.phase += dt / (1.6 - 0.4 * self.hard);
        }
        // Each oar may change its mind only between strokes.
        let fresh = before == 0.0 || self.phase >= 1.0;
        if self.phase >= 1.0 {
            self.phase = if working { self.phase - 1.0 } else { 0.0 };
        }
        for ((way, held), wanted) in self.way.iter_mut().zip(&mut self.pull).zip(wanted) {
            if fresh && wanted != 0.0 {
                *way = wanted.signum();
            }
            let pull = if working { wanted.abs() } else if self.phase > 0.0 { *held } else { 0.0 };
            *held += (pull - *held) * (1.0 - (-6.0 * dt).exp());
        }
        let caught = before == 0.0 && self.phase > 0.0 || self.phase < before && self.phase > 0.0;
        let released = before < DRIVE && self.phase >= DRIVE;
        self.splash = (self.splash - 2.0 * dt).max(0.0);
        if (caught || released) && self.afloat > 0.5 {
            self.splash = self.splash.max(self.pull[0].max(self.pull[1]));
        }
    }

    /// Forward thrust and turning effort of the two oars.
    fn thrust(&self) -> (f32, f32) {
        if self.phase <= 0.0 || self.phase >= DRIVE {
            return (0.0, 0.0);
        }
        let effort = (PI * self.phase / DRIVE).sin() * (0.75 + 0.45 * self.hard);
        let [starboard, port] = std::array::from_fn(|side| effort * self.pull[side] * self.way[side]);
        // Pulling on the port side turns her to starboard.
        (port + starboard, (port - starboard) * 1.2)
    }

    /// Moves the hull: sand, water, wind, rocks and the mooring.
    fn drift(&mut self, dt: f32, level: f32, ground: Ground, colliders: &Colliders) {
        if self.resting {
            // It stays put until the sea comes for it.
            let bed = ground(self.position.x, self.position.z).0;
            if level + 0.8 < bed || PROBES.iter().all(|&(x, z)| {
                let p = self.world(Vec3::new(x, 0.0, z));
                level - ground(p.x, p.z).0 < 0.05
            }) {
                return;
            }
            self.resting = false;
        }
        let (push, twist) = std::mem::take(&mut self.shoved);
        let mut slop = 0.0f32;
        let steps = (dt * 120.0).ceil().clamp(1.0, 12.0);
        let dt = dt / steps;
        let (wind_x, wind_z, wind) = (self.weather[0], self.weather[1], self.weather[2]);
        for _ in 0..steps as usize {
            let flat = quaternion(UP, PI - self.heading);
            // For each probe: where the keel would lie on the sand there, and
            // afloat, and how much of its weight the water carries.
            let probes = PROBES.map(|(x, z)| {
                let p = self.position + rotate(flat, Vec3::new(x, 0.0, z));
                let bed = ground(p.x, p.z);
                let water = level + sheet(p.x, p.z, 0.1, level, self.weather, bed);
                let lift = keel(z) + 0.1 * (x.abs() * 2.0);
                let sand = bed.0 - lift;
                // Deeper with water in it; bottom up the keel rides clear.
                let inverted = 0.5 - 0.5 * self.roll.cos();
                let float = water - DRAUGHT - lift * 0.3 - 0.13 * self.bilge + 0.42 * inverted;
                (sand, float, smoothstep(0.0, DRAUGHT, water - sand), water)
            });
            self.afloat = probes.iter().map(|p| p.2).sum::<f32>() / 5.0;
            let dry = 1.0 - self.afloat;
            let rest = probes.map(|(sand, float, _, _)| sand.max(float));
            let mean = rest.iter().sum::<f32>() / 5.0;
            // Heave, pitch and roll, each on a damped spring.
            self.velocity.y += ((mean - self.position.y) * 45.0 - self.velocity.y * 8.0) * dt;
            self.position.y += self.velocity.y * dt;
            let floor = probes.iter().map(|p| p.0).sum::<f32>() / 5.0 - 0.02;
            if self.position.y < floor {
                (self.position.y, self.velocity.y) = (floor, self.velocity.y.max(0.0));
            }
            let across = wind_x * self.heading.cos() + wind_z * self.heading.sin();
            let pitch = ((rest[0] - rest[1]) / 2.6).atan().clamp(-0.3, 0.3);
            let speed_now = self.velocity.x.hypot(self.velocity.z);
            self.rates.0 += ((pitch - self.pitch) * 28.0 - self.rates.0 * 6.0) * dt;
            self.pitch = (self.pitch + self.rates.0 * dt).clamp(-0.32, 0.32);

            // Roll. The water's slope across the beam is what it rights to.
            let slope = (((rest[2] - rest[3]) / 1.0).atan() + 0.09 * dry).clamp(-0.45, 0.45);
            let bed = ground(self.position.x, self.position.z);
            let (height, travel) = breaker(self.position.x, self.position.z, level, self.weather, bed);
            let beam = rotate(flat, X);
            let broad = travel.dot(beam);
            let excess = (height - 0.55).max(0.0) * self.afloat;
            let waves = -broad * broad.abs() * excess * 17.0;
            let breeze = -across * wind * wind * 0.4 * self.afloat;
            let aboard = self.crew == Crew::Rowing;
            // She throws her weight against it, a moment late.
            let wanted = if aboard { (-wrap(self.roll - slope) * 9.0 - self.rates.1 * 1.2).clamp(-2.2, 2.2) } else { 0.0 };
            self.counter += (wanted - self.counter) * (1.0 - (-4.0 * dt).exp());
            let heel = wrap(self.roll - slope);
            let inertia = 1.0 + 0.7 * self.bilge + if aboard { 0.15 } else { 0.0 };
            let righting = -14.0 * righting_arm(heel) * if self.over { 1.0 } else { 1.0 - 0.4 * self.bilge };
            let outside = if self.over { 0.1 * waves } else { waves + breeze + self.counter - self.spin * speed_now * 0.5 };
            let damping = 2.2 + 0.5 * speed_now;
            self.rates.1 = (self.rates.1 + ((righting + outside) / inertia - damping * self.rates.1) * dt).clamp(-3.5, 3.5);
            self.roll = wrap(self.roll + self.rates.1 * dt);
            if self.righting {
                // Hauled upright from beside it.
                let back = wrap(self.roll - slope);
                self.roll = wrap(self.roll - back.signum() * back.abs().min(2.8 * dt));
                self.rates.1 = 0.0;
                if back.abs() < 0.1 {
                    (self.righting, self.over, self.bilge) = (false, false, 0.45);
                }
            } else if !self.over {
                // Water over whichever gunwale is under, and off broken crests.
                let dipped = [(2, X), (3, -X)].map(|(probe, side)| {
                    probes[probe].3 - self.world(side * 0.66 + UP * 0.52).y
                });
                let under = dipped[0].max(dipped[1]).max(0.0) * self.afloat;
                let slopped = excess * broad.abs() + 0.12 * excess;
                self.bilge = (self.bilge + (under * 1.2 + slopped * 0.14) * dt).min(1.0);
                slop = slop.max((under * 6.0 + slopped * 1.5).min(1.0));
                if self.afloat > 0.4 && wrap(self.roll - slope).abs() > 1.2 {
                    (self.over, self.counter, self.bilge) = (true, 0.0, 0.0);
                    (self.pull, self.phase) = ([0.0; 2], 0.0);
                }
            }
            // It drains on the sand, and she bails while the oars rest.
            let emptying = if self.afloat < 0.3 { 0.2 } else if aboard && self.phase == 0.0 { 0.035 } else { 0.0 };
            self.bilge = (self.bilge - emptying * dt).max(0.0);
            // Broken water carries it along; an upturned hull goes where the
            // sea and wind take it.
            let carried = travel * (excess * (0.7 + 0.5 * broad.abs()) + if self.over { 0.18 * self.afloat } else { 0.0 });

            let (_, gx, gz) = ground(self.position.x, self.position.z);
            let slide = Vec3::new(gx, 0.0, gz) * (-GRAVITY * dry / (1.0 + gx * gx + gz * gz));
            let (thrust, torque) = self.thrust();
            let forward = self.forward();
            let breeze = Vec3::new(wind_x, 0.0, wind_z) * (0.02 * wind * wind * self.afloat);
            let force = push + slide + breeze + carried + forward * (thrust * self.afloat / (1.0 + 0.8 * self.bilge));
            let mut going = Vec3::new(self.velocity.x, 0.0, self.velocity.z) + force * dt;
            // The keel lets her run on and resists going sideways.
            let ahead = going.dot(forward);
            let aside = going - forward * ahead;
            let slowed = ahead.signum() * (ahead.abs() - (0.05 * ahead.abs() + 0.07 * ahead * ahead) * self.afloat * dt).max(0.0);
            going = forward * slowed + aside * (-2.5 * self.afloat * dt).exp();
            // Sand holds it.
            let drag = GRIP * GRAVITY * dry * dt;
            let speed = going.length();
            going = if speed <= drag { Vec3::ZERO } else { going * (1.0 - drag / speed) };
            (self.velocity.x, self.velocity.z) = (going.x, going.z);
            self.spin += (twist + torque * self.afloat / (1.0 + self.bilge)) * dt;
            self.spin *= (-1.2 * self.afloat * dt).exp();
            self.spin = self.spin.signum() * (self.spin.abs() - GRIP * 5.0 * dry * dt).max(0.0);
            self.heading = (self.heading + self.spin * dt).rem_euclid(TAU);
            self.position.x += self.velocity.x * dt;
            self.position.z += self.velocity.z * dt;
            self.bump(colliders);
            if !self.cast_off {
                let stake = self.site.0 + rotate(quaternion(UP, self.site.1), self.stake);
                let gap = self.world(Vec3::new(0.0, 0.5, HALF)) - stake;
                let length = gap.x.hypot(gap.z);
                if length > self.tether {
                    let out = Vec3::new(gap.x, 0.0, gap.z) / length;
                    self.position = self.position - out * (length - self.tether);
                    self.velocity = self.velocity - out * self.velocity.dot(out).max(0.0);
                }
            }
        }
        self.slop = (self.slop - dt * steps * 1.5).max(slop);
        // Oars fall out as it goes over and drift alongside.
        let dt = dt * steps;
        self.loose += (f32::from(self.over) - self.loose) * (1.0 - (-4.0 * dt).exp());
        let flat = quaternion(UP, PI - self.heading);
        for (side, at) in self.adrift.iter_mut().enumerate() {
            let mirror = [-1.0, 1.0][side];
            if !self.over {
                if self.loose < 0.05 {
                    *at = self.position + rotate(flat, Vec3::new(mirror * 0.7, 0.0, 0.0));
                }
                continue;
            }
            let home = self.position + rotate(flat, Vec3::new(mirror * (1.3 + 0.2 * side as f32), 0.0, mirror * 0.5));
            *at = at.lerp(home, 1.0 - (-0.5 * dt).exp());
            *at = *at + Vec3::new(wind_x, 0.0, wind_z) * (0.1 * wind * dt);
            let bed = ground(at.x, at.z).0;
            at.y = (level + swell(at.x, at.z, 0.1, self.weather)).max(bed) + 0.03;
        }
    }

    /// Rocks and whatever else is solid turn it aside.
    fn bump(&mut self, colliders: &Colliders) {
        for local in [Vec3::new(0.0, 0.35, 1.55), Vec3::new(0.0, 0.35, -1.55), Vec3::new(0.5, 0.3, 0.3), Vec3::new(-0.5, 0.3, 0.3)] {
            let p = self.world(local);
            let Some(contact) = colliders.touch(p, 0.2) else { continue };
            let normal = Vec3::new(contact.normal.x, 0.0, contact.normal.z).normalized_or(UP);
            if normal.y > 0.5 {
                continue;
            }
            self.position = self.position + normal * contact.depth.min(0.2);
            let into = self.velocity.dot(normal).min(0.0);
            self.velocity = self.velocity - normal * (into * 1.4);
            let arm = p - self.position;
            self.spin += (arm.x * normal.z - arm.z * normal.x) * -into * 0.3;
        }
    }

    /// An oar's pivot, direction towards the blade, and turn. 0 is starboard.
    fn oar(&self, side: usize, level: f32) -> (Vec3, Vec3, [f32; 4]) {
        let turn = self.turn();
        let mirror = [-1.0, 1.0][side];
        let pivot_local = Vec3::new(PIVOT.x * mirror, PIVOT.y, PIVOT.z);
        let pivot = self.position + rotate(turn, pivot_local);
        let p = self.phase;
        // From blades forward at the catch to aft at the finish, and back.
        let swing = if p < DRIVE { (PI * p / DRIVE).cos() } else { -(PI * (p - DRIVE) / (1.0 - DRIVE)).cos() };
        let pull = self.pull[side];
        let sweep = -0.05 + 0.5 * swing * self.way[side] * pull;
        let wet = pull * smoothstep(DRIVE + 0.07, DRIVE - 0.03, p).max(smoothstep(0.9, 1.0, p));
        let wet = if p > 0.0 { wet } else { 0.0 };
        let level_out = Vec3::new(mirror * sweep.cos(), 0.0, sweep.sin());
        // Dip just far enough to bury the blade where the water is now.
        let tip = pivot + rotate(turn, level_out) * 1.75;
        let water = level + swell(tip.x, tip.z, 0.1, self.weather);
        let bury = ((pivot.y - water + 0.09) / 1.75).clamp(0.05, 0.5).asin();
        let dip = (bury - 0.2).max(0.02) + wet * 0.2;
        let local = Vec3::new(level_out.x * dip.cos(), -dip.sin(), level_out.z * dip.cos());
        let along = rotate(turn, local).normalized_or(Z);
        let up = rotate(turn, UP);
        let up = (up - along * up.dot(along)).normalized_or(along.any_perpendicular());
        let square = smoothstep(DRIVE + 0.05, DRIVE - 0.02, p).max(smoothstep(0.86, 0.97, p)) * pull.min(1.0) * if p > 0.0 { 1.0 } else { 0.0 };
        let rotation = compose(from_frame(up.cross(along), up, along), quaternion(Z, square * FRAC_PI_2));
        (pivot, along, rotation)
    }

    /// Where an oar is now, somewhere between stowed and in use.
    pub(super) fn oar_pose(&self, side: usize, level: f32) -> (Vec3, [f32; 4]) {
        let (pivot, along) = self.stowed[side];
        let across = UP.cross(along).normalized_or(X);
        let lying = compose(self.turn(), from_frame(across, along.cross(across), along));
        let at = self.world(pivot);
        let (at, lying) = if self.manned <= 0.001 {
            (at, lying)
        } else {
            let (to, _, turned) = self.oar(side, level);
            (at.lerp(to, self.manned), blend(lying, turned, self.manned))
        };
        if self.loose <= 0.001 {
            return (at, lying);
        }
        // Flat on the water, blades turned as they fell.
        let adrift = quaternion(UP, PI - self.heading + [0.5, -0.9][side]);
        (at.lerp(self.adrift[side], self.loose), blend(lying, compose(adrift, quaternion(Z, FRAC_PI_2)), self.loose))
    }

    fn seat(&self, level: f32) -> Seat {
        let turn = self.turn();
        let p = self.phase;
        let swing = if p < DRIVE { (PI * p / DRIVE).cos() } else { -(PI * (p - DRIVE) / (1.0 - DRIVE)).cos() };
        let drive = swing * (self.pull[0] * self.way[0] + self.pull[1] * self.way[1]) * 0.5;
        let hands = std::array::from_fn(|side| {
            let (pivot, along, _) = self.oar(side, level);
            pivot - along * (OAR_INBOARD - 0.07)
        });
        Seat {
            hips: self.world(SEAT),
            turn,
            lean: 0.08 + 0.38 * drive,
            hands,
            feet: [-0.19, 0.19].map(|x| self.world(Vec3::new(x, 0.17, -0.4))),
        }
    }

    /// Moves her into, along with, or out of the boat.
    fn crew_act(&mut self, dt: f32, player: &mut Player) -> Option<Act> {
        let level = player.sea;
        if let Crew::Thrown { t, from, to } = self.crew {
            let t = t + dt;
            let k = (t / THROWN).min(1.0);
            player.position = from.lerp(to, k) + UP * (1.1 * (k * PI).sin());
            player.velocity = (to - from) / THROWN;
            player.gait = Gait::Air;
            (player.surge, player.charge, player.impact) = (0.0, 0.0, 0.0);
            self.crew = Crew::Thrown { t, from, to };
            if t >= THROWN {
                self.crew = Crew::Ashore;
                (player.position, player.velocity) = (to, Vec3::ZERO);
                player.gait = if to.y <= level - 1.1 { Gait::Swim } else { Gait::Ground };
            }
            return None;
        }
        let base = self.world(Vec3::new(0.0, 0.03, SEAT.z));
        // Standing beside it at `foot`, facing `heading`; `k` of the way in.
        let (k, foot, heading) = match self.crew {
            Crew::Ashore | Crew::Thrown { .. } => return None,
            Crew::Boarding { t, from, heading } => {
                let t = t + dt;
                self.crew = if t < CLIMB { Crew::Boarding { t, from, heading } } else { Crew::Rowing };
                (smoothstep(0.0, CLIMB, t), from, heading)
            }
            Crew::Rowing => (1.0, base, 0.0),
            Crew::Leaving { t, to, swim } => {
                let t = t + dt;
                let heading = (to.x - base.x).atan2(base.z - to.z).rem_euclid(TAU);
                if t >= CLIMB {
                    self.crew = Crew::Ashore;
                    (player.position, player.heading, player.velocity) = (to, heading, Vec3::ZERO);
                    player.gait = if swim { Gait::Swim } else { Gait::Ground };
                    return None;
                }
                self.crew = Crew::Leaving { t, to, swim };
                (1.0 - smoothstep(0.0, CLIMB, t), to, heading)
            }
        };
        let mut seat = self.seat(level);
        // Over the gunwale, not through it.
        let over = UP * (0.5 * (k * PI).sin());
        let stand = quaternion(UP, -heading);
        seat.hips = (foot + UP * 0.86).lerp(seat.hips, k) + over;
        seat.turn = blend(stand, seat.turn, k);
        seat.lean = seat.lean * k + 0.5 * (k * PI).sin();
        for side in 0..2 {
            let mirror = [-1.0, 1.0][side];
            let loose = foot + rotate(stand, Vec3::new(0.2 * mirror, 0.8, -0.1));
            seat.hands[side] = loose.lerp(seat.hands[side], k);
            let planted = foot + rotate(stand, Vec3::new(0.09 * mirror, 0.05, 0.0));
            seat.feet[side] = planted.lerp(seat.feet[side], k) + over * 1.3;
        }
        player.position = foot.lerp(base, k);
        player.velocity = Vec3::new(self.velocity.x, 0.0, self.velocity.z) * k;
        player.heading = if k > 0.5 { (self.heading + PI).rem_euclid(TAU) } else { heading };
        player.gait = Gait::Ground;
        (player.surge, player.charge, player.impact) = (0.0, 0.0, 0.0);
        Some(Act::Row(seat))
    }

    /// Hull, oars, mooring line and stake, for drawing.
    pub fn instances(&self, level: f32) -> [Instance; 5] {
        let part = |root: u32, position: Vec3, rotation: [f32; 4], seed: u32| Instance {
            position: [position.x, position.y, position.z],
            scale: 1.0,
            rotation,
            root,
            seed,
            flags: Instance::MOVING | Instance::KEEPS_LEAVES,
            cuts: 0,
        };
        let [hull, oar, line, stake] = self.roots;
        let [(a, p), (b, q)] = [0, 1].map(|side| self.oar_pose(side, level));
        let moored = quaternion(UP, self.site.1);
        let mut rope = part(line, self.site.0, moored, 2003);
        if self.cast_off {
            rope.flags |= Instance::HIDDEN;
        }
        let mut parts = [part(hull, self.position, self.turn(), 2000), part(oar, a, p, 2001), part(oar, b, q, 2002), rope, part(stake, self.site.0, moored, 2004)];
        if self.wrecked {
            for gone in &mut parts[..3] {
                gone.flags |= Instance::HIDDEN;
            }
        }
        parts
    }

    /// For the shaders: where the hull is, its turn, where the blades are, and
    /// how it moves and splashes.
    pub fn uniform(&self, level: f32) -> [[f32; 4]; 4] {
        let p = self.position;
        let [a, b] = [0, 1].map(|side| {
            let (pivot, along, _) = self.oar(side, level);
            pivot + along * 1.8
        });
        let v = self.velocity * self.afloat;
        // Heeled right over, the sea is let back in.
        let dry = f32::from(self.roll.abs() < 1.0);
        [[p.x, p.y, p.z, dry], self.turn(), [a.x, a.z, b.x, b.z], [v.x, v.z, self.splash * self.manned, self.slop]]
    }
}

// ------------------------------------------------------------------ rehearsal

/// Plays her through it for `study=row`: down to the boat, push it out, climb
/// in, turn for the open sea and row.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rehearsal {
    stage: u8,
    t: f32,
    /// Compass heading of the way down to the sea.
    seaward: f32,
}

impl Rehearsal {
    /// Advances by `dt`: moves her to the start, and says what to press and
    /// whether to get in or out.
    pub fn advance(&mut self, dt: f32, player: &mut Player, boat: &Boat, terrain: &Terrain) -> (Controls, Option<f32>, bool) {
        let mut controls = Controls::default();
        let mut aim = None;
        let mut act = false;
        self.t += dt;
        let next = |stage: u8, t: &mut f32| {
            *t = 0.0;
            stage + 1
        };
        match self.stage {
            0 => {
                let (_, gx, gz) = terrain.sample(boat.position.x, boat.position.z);
                let down = Vec3::new(-gx, 0.0, -gz).normalized_or(Z);
                self.seaward = down.x.atan2(-down.z).rem_euclid(TAU);
                // Square to whichever side faces inland.
                let flat = quaternion(UP, PI - boat.heading);
                let side = -unrotate(flat, down).x.signum();
                let p = boat.position + rotate(flat, Vec3::new(side * 1.3, 0.0, 0.0));
                player.position = Vec3::new(p.x, terrain.height(p.x, p.z), p.z);
                self.stage = next(self.stage, &mut self.t);
            }
            1 => {
                let to = boat.position - player.position;
                aim = Some(to.x.atan2(-to.z).rem_euclid(TAU));
                controls.forward = if self.t > 0.4 { 1.0 } else { 0.0 };
                controls.stroll = true;
                let bed = terrain.height(boat.position.x, boat.position.z);
                if boat.afloat > 0.97 && player.sea - bed > 0.45 || self.t > 25.0 {
                    self.stage = next(self.stage, &mut self.t);
                }
            }
            2 => {
                if self.t > 0.6 {
                    act = true;
                    self.stage = next(self.stage, &mut self.t);
                }
            }
            3 => {
                if self.t > CLIMB + 1.6 {
                    self.stage = next(self.stage, &mut self.t);
                }
            }
            _ => {
                let off = wrap(self.seaward - boat.heading);
                controls.right = (off * 2.0).clamp(-1.0, 1.0);
                if off.abs() < 0.08 {
                    controls.right = 0.0;
                }
                controls.forward = if off.abs() < 0.7 { 1.0 } else { 0.0 };
            }
        }
        (controls, aim, act)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// A plane beach: the ground falls towards +z at `slope`, through 0 at z = 0.
    fn beach(slope: f32) -> impl Fn(f32, f32) -> (f32, f32, f32) {
        move |_, z| ((-slope * z).max(-6.0), 0.0, if slope * z < 6.0 { -slope } else { 0.0 })
    }

    fn sail(boat: &mut Boat, seconds: f32, level: f32, ground: Ground, controls: Controls) {
        for _ in 0..(seconds / DT) as usize {
            boat.weather[3] += DT;
            boat.stroke(DT, &controls);
            boat.drift(DT, level, ground, &Colliders::default());
        }
    }

    fn open_water(wind: f32) -> Boat {
        let mut boat = Boat::beached(Vec3::new(0.0, -DRAUGHT, 100.0), PI, 0.0, 0.0);
        (boat.resting, boat.cast_off, boat.weather[2]) = (false, true, wind);
        boat
    }

    #[test]
    fn the_water_agrees_with_the_shader_formula() {
        // Worked out apart from this code, from the text of the shaders.
        let wind = [0.764_842_2, 0.644_217_7, 0.45, 10.0];
        for (x, z, spacing, expected) in [(0.0, 0.0, 0.1, SWELL[0]), (13.5, -7.25, 0.1, SWELL[1]), (-120.0, 45.0, 3.0, SWELL[2])] {
            let got = swell(x, z, spacing, wind);
            assert!((got - expected).abs() < 2.0e-4, "swell {x},{z}: {got} not {expected}");
        }
        for (x, z, bed, expected) in [(4.0, 9.0, (-20.0, 0.0, 0.0), SHEET[0]), (4.0, 9.0, (-0.4, 0.05, -0.02), SHEET[1])] {
            let got = sheet(x, z, 0.1, 0.3, wind, bed);
            assert!((got - expected).abs() < 2.0e-4, "sheet over {bed:?}: {got} not {expected}");
        }
    }

    const SWELL: [f32; 3] = [-0.074044, 0.000554, -0.031709];
    const SHEET: [f32; 2] = [0.095765, 0.489306];

    #[test]
    fn rowing_reaches_a_fair_speed_glides_and_turns() {
        let sea = beach(0.2);
        let mut boat = open_water(0.2);
        let pull = Controls { forward: 1.0, ..Controls::default() };
        sail(&mut boat, 12.0, 0.0, &sea, pull);
        let mut speeds = Vec::new();
        for _ in 0..96 {
            sail(&mut boat, DT, 0.0, &sea, pull);
            speeds.push(boat.velocity.dot(boat.forward()));
        }
        let mean = speeds.iter().sum::<f32>() / speeds.len() as f32;
        assert!((1.6..2.6).contains(&mean), "{mean}");
        let (low, high) = speeds.iter().fold((9.0f32, 0.0f32), |(low, high), &v| (low.min(v), high.max(v)));
        assert!(high - low > 0.2 && low > 1.0, "no surge and glide: {low} to {high}");
        sail(&mut boat, 12.0, 0.0, &sea, Controls { sprint: true, ..pull });
        assert!(boat.velocity.dot(boat.forward()) > mean + 0.2);
        let speed = boat.velocity.length();
        sail(&mut boat, 2.0, 0.0, &sea, Controls::default());
        assert!(boat.velocity.length() > 0.6 * speed, "stopped dead");

        let mut boat = open_water(0.2);
        sail(&mut boat, 6.0, 0.0, &sea, Controls { right: 1.0, ..Controls::default() });
        let turned = wrap(boat.heading - PI);
        assert!(turned > 0.8, "D turned {turned}");
        assert!((boat.position - Vec3::new(0.0, boat.position.y, 100.0)).length() < 1.5);
        let mut boat = open_water(0.2);
        sail(&mut boat, 8.0, 0.0, &sea, Controls { forward: -1.0, ..Controls::default() });
        assert!(boat.velocity.dot(boat.forward()) < -0.8, "S did not back water");
    }

    /// Sea over a shelving beach, the boat in the surf with `heading`; true if
    /// it went over within `seconds`, and the greatest heel.
    fn in_the_surf(wind: f32, heading: f32, seconds: f32) -> (Option<f32>, f32, Boat) {
        let sand = beach(0.05);
        let mut boat = open_water(wind);
        (boat.position.z, boat.heading) = (40.0, heading);
        boat.weather[0] = 0.0;
        boat.weather[1] = -1.0;
        let mut most = 0.0f32;
        for step in 0..(seconds / DT) as usize {
            // Held where the waves break, on the heading given.
            (boat.position.x, boat.position.z, boat.heading, boat.spin) = (0.0, 40.0, heading, 0.0);
            sail(&mut boat, DT, 0.0, &sand, Controls::default());
            most = most.max(boat.roll.abs());
            if boat.over {
                return (Some(step as f32 * DT), most, boat);
            }
        }
        (None, most, boat)
    }

    #[test]
    fn calm_water_never_tips_it() {
        for heading in [0.0, 0.8, FRAC_PI_2, PI, 4.7] {
            let (over, most, boat) = in_the_surf(0.0, heading, 90.0);
            assert!(over.is_none() && most < 0.3 && boat.bilge < 0.05, "{heading}: {most} {}", boat.bilge);
        }
        // And the everyday breeze only rocks it.
        let (over, most, _) = in_the_surf(0.45, FRAC_PI_2, 90.0);
        assert!(over.is_none() && (0.03..0.9).contains(&most), "{most}");
    }

    #[test]
    fn broadside_to_breakers_it_goes_over_and_bow_on_it_does_not() {
        for heading in [FRAC_PI_2, -FRAC_PI_2] {
            let (over, _, _) = in_the_surf(1.8, heading, 60.0);
            assert!(over.is_some(), "stayed up beam on");
        }
        for heading in [0.0, PI] {
            let (over, most, _) = in_the_surf(1.8, heading, 60.0);
            assert!(over.is_none(), "went over end on at {over:?}, {most}");
        }
    }

    #[test]
    fn the_righting_arm_grows_peaks_and_gives_out() {
        assert!(righting_arm(0.2) > 0.15 && righting_arm(0.68) > righting_arm(0.3) && righting_arm(0.68) > righting_arm(1.0));
        assert!(righting_arm(1.12) > 0.0 && righting_arm(1.3) < 0.0 && righting_arm(-1.3) > 0.0);
        assert!(righting_arm(PI).abs() < 1.0e-5);
    }

    #[test]
    fn she_is_thrown_clear_rights_it_and_rows_again() {
        let sand = beach(0.05);
        let colliders = Colliders::default();
        let view = Camera { position: Vec3::ZERO, yaw: PI, pitch: 0.0, fov: 1.0 };
        let still = Controls::default();
        let mut boat = open_water(1.9);
        (boat.position.z, boat.heading, boat.crew) = (40.0, FRAC_PI_2, Crew::Rowing);
        (boat.weather[0], boat.weather[1]) = (0.0, -1.0);
        let mut player = Player::new(boat.position, 0.0);
        player.sea = 0.0;
        for _ in 0..(90.0 / DT) as usize {
            (boat.heading, boat.spin) = (FRAC_PI_2, 0.0);
            boat.step(DT, &mut player, &still, &view, &sand, &colliders, true);
            if boat.over && !boat.occupied() {
                break;
            }
        }
        assert!(boat.over && !boat.occupied(), "never went over");
        let away = player.position - boat.position;
        assert!(player.gait == Gait::Swim && away.x.hypot(away.z) > 0.8, "{:?} {away:?}", player.gait);
        // Bottom up and drifting for the beach, oars alongside.
        boat.weather[2] = 0.3;
        let was = boat.position.z;
        sail(&mut boat, 20.0, 0.0, &sand, still);
        assert!(boat.over && rotate(boat.turn(), UP).y < -0.7 && boat.position.z < was - 1.0, "{was} {}", boat.position.z);
        assert!(boat.adrift.iter().all(|oar| (*oar - boat.position).length() < 4.0 && oar.y > -0.3));
        // E beside it: upright again, and it can be rowed.
        player.position = boat.position + Vec3::new(1.2, -1.0, 0.0);
        assert!(boat.board(&player, &sand, &colliders));
        sail(&mut boat, 3.0, 0.0, &sand, still);
        assert!(!boat.over && boat.roll.abs() < 0.4 && boat.bilge > 0.2);
        player.position = boat.position + Vec3::new(1.2, -1.0, 0.0);
        assert!(boat.board(&player, &sand, &colliders));
        for _ in 0..150 {
            boat.step(DT, &mut player, &still, &view, &sand, &colliders, true);
        }
        assert!(boat.rowing());
        let wet = boat.bilge;
        for _ in 0..600 {
            boat.step(DT, &mut player, &still, &view, &sand, &colliders, true);
        }
        assert!(boat.bilge < wet, "she does not bail");
    }

    #[test]
    fn it_grounds_when_the_tide_leaves_and_floats_when_it_returns() {
        let sand = beach(0.05);
        let mut boat = Boat::beached(Vec3::new(0.0, -0.25, 4.0), PI, 0.0, 0.0);
        boat.cast_off = true;
        // High water lifts it, low water sets it down and holds it.
        sail(&mut boat, 6.0, 0.45, &sand, Controls::default());
        assert!(boat.afloat > 0.9 && boat.position.y > 0.1, "{} {}", boat.afloat, boat.position.y);
        sail(&mut boat, 6.0, -0.45, &sand, Controls::default());
        let left = boat.position;
        assert!(boat.afloat < 0.05 && (left.y - sand(left.x, left.z).0).abs() < 0.12, "{} {left:?}", boat.afloat);
        sail(&mut boat, 6.0, -0.45, &sand, Controls { forward: 1.0, ..Controls::default() });
        assert!((boat.position - left).length() < 0.1, "rowed across dry sand");
        // Rowing at a beach runs it aground.
        let mut boat = open_water(0.2);
        (boat.position.z, boat.heading) = (25.0, 0.0);
        sail(&mut boat, 40.0, 0.0, &sand, Controls { forward: 1.0, ..Controls::default() });
        assert!(boat.position.z > -4.0 && boat.velocity.length() < 0.3, "{:?} {:?}", boat.position, boat.velocity);
    }

    #[test]
    fn she_pushes_it_out_climbs_in_and_gets_out_somewhere_sound() {
        let sand = beach(0.06);
        let level = 0.2;
        let colliders = Colliders::default();
        // Dry, along the shore, a dozen metres up the beach.
        let start = Vec3::new(0.0, sand(0.0, -8.0).0, -8.0);
        let mut boat = Boat::beached(start, FRAC_PI_2, 0.0, 0.09);
        let mut player = Player::new(Vec3::new(0.0, sand(0.0, -9.2).0, -9.2), PI);
        player.sea = level;
        // Looking and walking towards +z, the sea.
        let view = Camera { position: Vec3::ZERO, yaw: PI, pitch: 0.0, fov: 1.0 };
        let walk = Controls { forward: 1.0, stroll: true, ..Controls::default() };
        let mut pushing = 0;
        for _ in 0..(30.0 / DT) as usize {
            // Only the boat moves her here, so follow it as walking would.
            let to = boat.position - player.position;
            if to.x.hypot(to.z) > 0.9 {
                player.position = player.position + Vec3::new(to.x, 0.0, to.z).normalized_or(Z) * (1.8 * DT);
            }
            player.position.y = sand(player.position.x, player.position.z).0.max(level - 1.15);
            player.gait = if player.position.y <= level - 1.1 { Gait::Swim } else { Gait::Ground };
            let act = boat.step(DT, &mut player, &walk, &view, &sand, &colliders, true);
            pushing += usize::from(matches!(act, Some(Act::Shove { .. })));
            if boat.afloat > 0.98 && boat.position.z > 1.5 {
                break;
            }
        }
        assert!(pushing > 100, "{pushing}");
        assert!(boat.afloat > 0.98 && boat.position.z > 1.0, "{} {:?}", boat.afloat, boat.position);
        // In, then out again by the shore.
        assert!(boat.within_reach(&player), "{:?} {:?}", player.position, boat.position);
        boat.crew = Crew::Boarding { t: 0.0, from: player.position, heading: player.heading };
        for _ in 0..120 {
            boat.step(DT, &mut player, &Controls::default(), &view, &sand, &colliders, true);
        }
        assert!(boat.rowing());
        assert!((player.position - boat.world(Vec3::new(0.0, 0.03, SEAT.z))).length() < 1.0e-3);
        for (deep, z) in [(false, 5.0), (true, 90.0)] {
            boat.position.z = z;
            sail(&mut boat, 2.0, level, &sand, Controls::default());
            let (to, swim) = boat.landing(&sand, &colliders, level);
            assert_eq!(swim, deep, "{to:?}");
            boat.crew = Crew::Leaving { t: 0.0, to, swim };
            for _ in 0..90 {
                boat.step(DT, &mut player, &Controls::default(), &view, &sand, &colliders, true);
            }
            assert!(!boat.occupied() && player.position == to);
            let local = boat.local(player.position);
            assert!(local.x.abs() > width(local.z.clamp(-1.4, 1.4)) || local.z.abs() > HALF, "left inside the hull");
            if swim {
                assert_eq!(player.gait, Gait::Swim);
            } else {
                assert!((player.position.y - sand(to.x, to.z).0).abs() < 1.0e-4 && player.position.y > level - 0.7);
            }
            boat.crew = Crew::Rowing;
        }
    }

    /// What `study=capsize` films.
    #[test]
    fn off_the_islands_beach_a_beam_sea_rolls_her_over() {
        use crate::world::play::Play;
        use crate::world::renderer::Environment;
        use crate::world::scenes::Scene;
        let world = World::build(&Scene::Island, 7).unwrap();
        let mut play = Play::new(&world);
        let started = Environment { wind: 1.8, time: 10.0, ..Environment::default() };
        play.sea_state(&started);
        play.float_boat(&world, 2.2);
        let boat = play.boat.expect("a boat");
        let (_, gx, gz) = world.terrain.sample(boat.position.x, boat.position.z);
        play.sea_state(&Environment { wind_heading: gz.atan2(gx), ..started });
        play.boat.as_mut().expect("a boat").man();
        let mut over = None;
        for step in 0..60 * 90 {
            play.update(DT, &Controls::default(), &world);
            let b = play.boat.expect("a boat");
            if step % 120 == 0 {
                let bed = world.terrain.height(b.position.x, b.position.z);
                println!("t {} heel {:.2} bilge {:.2} depth {:.1} at {:?}", step / 60, b.heel(), b.bilge, play.player.sea - bed, b.position);
            }
            if b.over {
                over = Some(step as f32 * DT);
                break;
            }
        }
        println!("over at {over:?}");
        assert!(over.is_some());
    }

    /// The whole of it on the island's own beach, as `study=row` plays it.
    #[test]
    fn on_the_island_she_launches_it_and_rows_out() {
        use crate::world::play::Play;
        use crate::world::renderer::Environment;
        use crate::world::scenes::Scene;
        let world = World::build(&Scene::Island, 7).unwrap();
        let mut play = Play::new(&world);
        let mut script = Rehearsal::default();
        let (mut boarded, mut launched) = (None, None);
        let start = world.boat.expect("a boat").position;
        for frame in 0..(60.0 / DT) as usize {
            let time = frame as f32 * DT;
            play.sea_state(&Environment { time, ..Environment::default() });
            let boat = play.boat.expect("a boat");
            let (controls, aim, act) = script.advance(DT, &mut play.player, &boat, &world.terrain);
            play.follow.yaw = aim.unwrap_or(play.follow.yaw);
            if act {
                assert!(play.use_boat(&world), "out of reach at {time}");
                launched = Some(time);
            }
            play.update(DT, &controls, &world);
            if boarded.is_none() && play.boat.is_some_and(|b| b.rowing()) {
                boarded = Some(time);
            }
            if frame % 120 == 0 {
                let b = play.boat.expect("a boat");
                println!("t {time:.0} stage {} afloat {:.2} speed {:.2} heading {:.2} moved {:.1}", script.stage, b.afloat, b.velocity.length(), b.heading, (b.position - start).length());
            }
        }
        let boat = play.boat.expect("a boat");
        println!("launched {launched:?} boarded {boarded:?}");
        assert!(launched.is_some_and(|t| t < 25.0), "never got it afloat");
        assert!(boat.rowing() && boat.afloat > 0.9);
        assert!((boat.position - start).length() > 25.0 && boat.velocity.length() > 1.2);
        assert!(play.use_boat(&world));
        for _ in 0..90 {
            play.update(DT, &Controls::default(), &world);
        }
        assert!(!play.aboard() && play.player.position.y > play.player.sea - 1.4);
    }
}
