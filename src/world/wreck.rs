//! The boat cut to pieces. A hull that is open to the sea fills through the
//! cut, dips that end, stands up and slides under to lie on the bed. Oars,
//! splinters and anything severed above the water float.
//!
//! Nothing is rebuilt: every piece draws the boat's own assets, clipped by the
//! cuts, with a new cross-section where the planks were parted.

use std::f32::consts::{FRAC_PI_2, PI};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::boat::{keel, sheer, swell, width, Boat, Ground, HALF, OAR_INBOARD};
use super::collide::Blow;
use super::hero::quaternion;
use super::noise::Rng;
use super::scatter::{rotate, unrotate, Instance};
use super::sunder::{Cut, Sunder};

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const GRAVITY: f32 = 9.81;
const EVERYWHERE: f32 = 1.0e6;
/// A hull section open below this height, in its own space, takes the sea in.
const WATERLINE: f32 = 0.24;
const MAX_HULL: usize = 4;
const MAX_OARS: usize = 4;
const CHIPS: usize = 6;
/// Moving instances a wreck can come to: sections with three cuts' faces each,
/// oars and splinters.
pub const MAX_WRECK_INSTANCES: usize = MAX_HULL * 4 + MAX_OARS + CHIPS;
/// Thwarts: distance forward of amidships and half width.
const THWARTS: [(f32, f32); 3] = [(-0.95, 0.56), (0.15, 0.62), (1.0, 0.45)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hull,
    Oar,
    Chip,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub kind: Kind,
    root: u32,
    scale: f32,
    cuts: Vec<Cut>,
    /// The cuts as uploaded; 0 when whole.
    record: u32,
    /// Cross-sections glued on.
    caps: Vec<u32>,
    /// Points of its planks, in the asset's space.
    points: Vec<Vec3>,
    middle: Vec3,
    /// Where `middle` is in the world.
    pub position: Vec3,
    turn: [f32; 4],
    velocity: Vec3,
    spin: Vec3,
    /// Towards the open end, in the asset's space.
    open: Vec3,
    pub floods: bool,
    flood: f32,
    still: f32,
    pub resting: bool,
    /// How it cants when it lies on the bottom.
    cant: Vec3,
}

#[derive(Clone, Debug)]
pub struct Wreck {
    pub parts: Vec<Part>,
    seed: u32,
}

/// The planking's mid surface, as in doodads.rs.
fn plank(side: f32, z: f32, v: f32, inset: f32) -> Vec3 {
    let w = (width(z) - inset).max(0.0) * (v * FRAC_PI_2).sin().powf(0.75);
    Vec3::new(side * w, keel(z) + inset + (sheer(z) - keel(z) - inset) * v.powf(1.7), z)
}

fn hull_points() -> Vec<Vec3> {
    let mut points = Vec::new();
    for i in 0..=28 {
        let z = HALF * (i as f32 / 14.0 - 1.0);
        for j in 0..=6 {
            points.extend([-1.0, 1.0].map(|side| plank(side, z, j as f32 / 6.0, 0.022)));
        }
    }
    for (z, half) in THWARTS {
        points.extend((-2..=2).map(|i| Vec3::new(half * i as f32 / 2.0, 0.37, z)));
    }
    points
}

fn oar_points() -> Vec<Vec3> {
    (0..=26).map(|i| Vec3::new(0.0, 0.0, -OAR_INBOARD + 2.69 * i as f32 / 26.0)).collect()
}

/// The ends of the planks, thwarts and gunwales where `cut` passes: fresh wood
/// round a hollow.
fn section(cut: &Cut, earlier: &[Cut]) -> Vec<SourceSurfel> {
    let mut out = Vec::new();
    let mut put = |p: Vec3, shade: f32| {
        let off = cut.normal.dot(p) - cut.offset;
        if off.abs() < 0.011 && earlier.iter().all(|c| c.distance(p) < 0.0) {
            let color = [0.66 * shade, 0.46 * shade, 0.24 * shade];
            let at = p - cut.normal * off;
            out.push(SourceSurfel { closed: false, ..SourceSurfel::disc(at, cut.normal, 0.016, color, Material::Solid) });
        }
    };
    for i in 0..=420 {
        let z = HALF * (i as f32 / 210.0 - 1.0);
        for j in 0..=44 {
            let v = j as f32 / 44.0;
            for side in [-1.0, 1.0] {
                for k in 0..4 {
                    let grain = 1.0 + 0.18 * ((v * 31.0).floor() % 2.0) - 0.12 * f32::from(k == 0 || k == 3);
                    put(plank(side, z, v, 0.015 * k as f32), grain);
                }
            }
        }
        // Gunwales, then the thwarts.
        for side in [-1.0f32, 1.0] {
            for a in 0..8 {
                let angle = a as f32 * PI / 4.0;
                for r in [0.012, 0.03] {
                    put(Vec3::new(side * (width(z) - 0.02) + r * angle.cos(), sheer(z) + 0.01 + r * angle.sin(), z), 0.85);
                }
            }
        }
    }
    for (z, half) in THWARTS {
        for i in 0..60 {
            for j in 0..12 {
                let x = half * (i as f32 / 29.5 - 1.0);
                let across = z - 0.11 + 0.02 * j as f32;
                put(Vec3::new(x, 0.37, across), 1.0);
                put(Vec3::new(x, 0.39, across), 0.9);
            }
        }
    }
    out.truncate(super::sunder::CAP_SURFELS);
    out
}

impl Part {
    fn new(kind: Kind, root: u32, points: Vec<Vec3>, origin: Vec3, turn: [f32; 4], velocity: Vec3) -> Self {
        let middle = points.iter().fold(Vec3::ZERO, |sum, p| sum + *p) / points.len().max(1) as f32;
        Self {
            kind,
            root,
            scale: 1.0,
            cuts: Vec::new(),
            record: 0,
            caps: Vec::new(),
            points,
            middle,
            position: origin + rotate(turn, middle),
            turn,
            velocity,
            spin: Vec3::ZERO,
            open: Vec3::ZERO,
            floods: false,
            flood: 0.0,
            still: 0.0,
            resting: false,
            cant: UP,
        }
    }

    pub fn world(&self, local: Vec3) -> Vec3 {
        self.position + rotate(self.turn, (local - self.middle) * self.scale)
    }

    fn origin(&self) -> Vec3 {
        self.world(Vec3::ZERO)
    }

    pub fn lowest(&self) -> f32 {
        self.points.iter().map(|&p| self.world(p).y).fold(f32::MAX, f32::min)
    }

    pub fn highest(&self) -> f32 {
        self.points.iter().map(|&p| self.world(p).y).fold(f32::MIN, f32::max)
    }

    /// Whether the blade's fan passes through it: points on both sides of the
    /// plane, and some of them within its reach.
    fn met_by(&self, blow: &Blow) -> bool {
        let normal = blow.normal();
        let (mut above, mut below, mut reached) = (0, 0, false);
        for &local in &self.points {
            let rel = self.world(local) - blow.origin;
            let side = rel.dot(normal);
            if side > 0.0 {
                above += 1;
            } else {
                below += 1;
            }
            let flat = rel - normal * side;
            let along = flat.dot(blow.forward);
            let across = flat.dot(blow.side - blow.forward * blow.side.dot(blow.forward));
            let distance = flat.length();
            reached |= side.abs() < 0.2
                && distance >= blow.start
                && distance <= blow.reach
                && across.atan2(along).abs() <= blow.spread;
        }
        reached && above >= 3 && below >= 3
    }

    /// The two sides of it, cut along the plane of the blow.
    fn halves(&self, blow: &Blow, sunder: &mut Sunder) -> [Part; 2] {
        let normal = unrotate(self.turn, blow.normal()).normalized_or(UP);
        let offset = normal.dot(unrotate(self.turn, blow.origin - self.origin()) / self.scale);
        let cut = Cut { normal, offset, center: Vec3::ZERO, radius: EVERYWHERE, inside: true, rough: false };
        let cap = (self.kind == Kind::Hull).then(|| section(&cut, &self.cuts)).filter(|s| !s.is_empty());
        // The lowest the hollow reaches on the plane says whether water gets in.
        let lowest = cap.iter().flatten().map(|s| s.position.y).fold(f32::MAX, f32::min);
        let cap = cap.map(|surfels| sunder.lend_cap(SurfelAsset::build("cap", surfels)));
        [true, false].map(|inside| {
            let cut = Cut { inside, ..cut };
            let mut part = self.clone();
            part.cuts.push(cut);
            part.points.retain(|&p| cut.distance(p) < 0.0);
            part.record = sunder.lend(&part.cuts);
            part.caps.extend(cap);
            let position = self.position;
            part.middle = part.points.iter().fold(Vec3::ZERO, |sum, p| sum + *p) / part.points.len().max(1) as f32;
            part.position = position + rotate(self.turn, (part.middle - self.middle) * self.scale);
            let away = blow.normal() * if inside { 1.0 } else { -1.0 };
            part.velocity = self.velocity + away * 0.55 + blow.motion() * 0.25 + UP * 0.5;
            part.spin = self.spin + away.cross(UP) * -0.35;
            part.open = normal * (offset - normal.dot(part.middle)).signum();
            part.floods |= self.kind == Kind::Hull && lowest < WATERLINE;
            part.cant = (UP + away * 0.3).normalized_or(UP);
            (part.resting, part.still) = (false, 0.0);
            part
        })
    }

    fn step(&mut self, dt: f32, level: f32, weather: [f32; 4], ground: Ground) {
        if self.resting {
            return;
        }
        let water = level + swell(self.position.x, self.position.z, 0.1, weather);
        let total = self.points.len().max(1) as f32;
        let wet = self.points.iter().filter(|&&p| self.world(p).y < water).count() as f32 / total;
        if self.floods && wet > 0.05 {
            self.flood = (self.flood + dt * 0.17).min(1.0);
        }
        let lift = if self.floods { 2.4 * (1.0 - self.flood) + 0.45 } else { 2.4 };
        self.velocity.y += (lift * wet - 1.0) * GRAVITY * dt;
        self.velocity = self.velocity * (-(if self.floods { 3.5 } else { 4.0 } * wet + 0.1) * dt).exp();
        if !self.floods && wet > 0.0 {
            self.velocity = self.velocity + Vec3::new(weather[0], 0.0, weather[1]) * (0.25 * weather[2] * dt);
        }
        self.position = self.position + self.velocity * dt;

        // The lowest of it against the ground.
        let mut sunk = f32::MIN;
        for &local in &self.points {
            let p = self.world(local);
            sunk = sunk.max(ground(p.x, p.z).0 - p.y);
        }
        // Within a finger of the bed counts as lying on it.
        let grounded = sunk > -0.04;
        if sunk > 0.0 {
            self.position.y += sunk;
            self.velocity.y = self.velocity.y.max(0.0);
            let grip = (-7.0 * dt).exp();
            (self.velocity.x, self.velocity.z) = (self.velocity.x * grip, self.velocity.z * grip);
        }

        let up = rotate(self.turn, UP);
        let mut torque = up.cross(UP) * (5.0 * wet * (1.0 - self.flood));
        if self.kind == Kind::Oar {
            // A shaft floats and lies flat.
            let along = rotate(self.turn, Vec3::new(0.0, 0.0, 1.0));
            torque = torque + along.cross(Vec3::new(along.x, 0.0, along.z).normalized_or(along)) * 6.0;
        }
        if self.floods && !grounded {
            // The open end goes down first.
            torque = torque + rotate(self.turn, self.open).cross(-UP) * (10.0 * self.flood * wet.max(0.3));
        }
        if grounded {
            // It topples over and lies canted.
            torque = torque + up.cross(self.cant) * 5.0;
        }
        self.spin = (self.spin + torque * dt) * (-(1.2 + 2.0 * wet + if grounded { 2.0 } else { 0.0 }) * dt).exp();
        let q = self.turn;
        let w = Vec3::new(q[0], q[1], q[2]);
        let turning = self.spin * q[3] + self.spin.cross(w);
        let turned = [
            q[0] + 0.5 * dt * turning.x,
            q[1] + 0.5 * dt * turning.y,
            q[2] + 0.5 * dt * turning.z,
            q[3] - 0.5 * dt * self.spin.dot(w),
        ];
        let length = turned.iter().map(|c| c * c).sum::<f32>().sqrt();
        self.turn = turned.map(|c| c / length);

        let quiet = grounded && self.velocity.length() < 0.3 && self.spin.length() < 0.4;
        // Settling bumps do not start the count again.
        self.still = if quiet { self.still + dt } else { (self.still - dt).max(0.0) };
        if self.still > 1.5 {
            (self.resting, self.velocity, self.spin) = (true, Vec3::ZERO, Vec3::ZERO);
        }
    }

    /// Filling or on the way down, to stir the water over it.
    fn stirring(&self) -> bool {
        self.floods && self.flood > 0.03 && !self.resting && self.velocity.length() > 0.12
    }
}

impl Wreck {
    /// The boat as it is, not yet cut.
    fn of(boat: &Boat, level: f32) -> Self {
        let [hull, oar] = boat.roots();
        let velocity = boat.velocity;
        let mut parts = vec![Part::new(Kind::Hull, hull, hull_points(), boat.position, boat.turn(), velocity)];
        parts.extend([0, 1].map(|side| {
            let (at, turn) = boat.oar_pose(side, level);
            Part::new(Kind::Oar, oar, oar_points(), at, turn, velocity)
        }));
        Self { parts, seed: 0x3177 }
    }

    /// Lets a blade fall on the boat, or on what is left of it. True if it
    /// cut anything.
    pub fn strike(wreck: &mut Option<Wreck>, boat: &mut Boat, blow: &Blow, sunder: &mut Sunder, level: f32) -> bool {
        let mut now = wreck.clone().unwrap_or_else(|| Self::of(boat, level));
        let mut parts = Vec::new();
        let mut counts = [0; 3];
        for part in &now.parts {
            counts[part.kind as usize] += 1;
        }
        let mut cut_any = false;
        let mut splinters = None;
        for part in std::mem::take(&mut now.parts) {
            let room = match part.kind {
                Kind::Hull => counts[0] < MAX_HULL && part.cuts.len() < 3,
                Kind::Oar => counts[1] < MAX_OARS && part.cuts.len() < 2,
                Kind::Chip => false,
            };
            if !room || !part.met_by(blow) {
                parts.push(part);
                continue;
            }
            counts[part.kind as usize] += 1;
            cut_any = true;
            if part.kind == Kind::Hull {
                splinters = Some(part.position);
            }
            parts.extend(part.halves(blow, sunder).into_iter().filter(|half| half.points.len() >= 2));
        }
        if !cut_any {
            return false;
        }
        if let Some(at) = splinters.filter(|_| counts[2] == 0) {
            let mut rng = Rng::new(0x5B11);
            for _ in 0..CHIPS {
                let turn = quaternion(rng.direction(), rng.range(0.0, 6.0));
                let points = vec![Vec3::new(0.0, 0.0, -0.3), Vec3::new(0.0, 0.0, 0.3), Vec3::new(0.0, 0.0, 0.9)];
                let velocity = blow.motion() * rng.range(0.3, 1.6) + rng.direction() * 1.2 + UP * rng.range(1.0, 2.6);
                let mut chip = Part::new(Kind::Chip, boat.roots()[1], points, at + rng.direction() * 0.3, turn, velocity);
                chip.scale = rng.range(0.09, 0.16);
                chip.spin = rng.direction() * 7.0;
                parts.push(chip);
            }
        }
        now.parts = parts;
        *wreck = Some(now);
        boat.wreck();
        true
    }

    pub fn update(&mut self, dt: f32, level: f32, weather: [f32; 4], ground: Ground) {
        let steps = (dt * 120.0).ceil().clamp(1.0, 12.0);
        for part in &mut self.parts {
            for _ in 0..steps as usize {
                part.step(dt / steps, level, weather, ground);
            }
        }
    }

    pub fn instances(&self) -> impl Iterator<Item = Instance> + '_ {
        self.parts.iter().flat_map(move |part| {
            let p = part.origin();
            let instance = move |root: u32| Instance {
                position: [p.x, p.y, p.z],
                scale: part.scale,
                rotation: part.turn,
                root,
                seed: self.seed,
                flags: Instance::MOVING | Instance::KEEPS_LEAVES | if part.record == 0 { 0 } else { Instance::CUT },
                cuts: part.record,
            };
            std::iter::once(instance(part.root)).chain(part.caps.iter().map(move |&cap| instance(cap)))
        })
    }

    /// Stands in for `Boat::uniform`: foam and bubbles over what is going
    /// under. The sea is kept out of a section only if it is still closed to it.
    pub fn uniform(&self) -> [[f32; 4]; 4] {
        let dry = self
            .parts
            .iter()
            .filter(|part| part.kind == Kind::Hull && !part.floods && rotate(part.turn, UP).y > 0.6)
            .max_by_key(|part| part.points.len());
        let (hull, turn) = dry.map_or(([0.0; 4], [0.0, 0.0, 0.0, 1.0]), |part| {
            let p = part.origin();
            ([p.x, p.y, p.z, 1.0], part.turn)
        });
        let mut stirring = self.parts.iter().filter(|part| part.stirring());
        let first = stirring.next().map(|part| part.position);
        let second = stirring.next().map(|part| part.position).or(first);
        let blades = first.zip(second).map_or([1.0e6; 4], |(a, b)| [a.x, a.z, b.x, b.z]);
        [hull, turn, blades, [0.0, 0.0, if first.is_some() { 2.0 } else { 0.0 }, 0.0]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::play::Play;
    use crate::world::renderer::Environment;
    use crate::world::scenes::{Scene, World};
    use crate::world::player::Controls;

    const DT: f32 = 1.0 / 60.0;

    fn run(play: &mut Play, world: &World, seconds: f32) {
        for _ in 0..(seconds / DT) as usize {
            play.update(DT, &Controls::default(), world);
        }
    }

    fn hulls(play: &Play) -> Vec<&Part> {
        play.wreck.iter().flat_map(|wreck| &wreck.parts).filter(|part| part.kind == Kind::Hull).collect()
    }

    /// Her blade straight down across the middle of the boat.
    fn chop(play: &mut Play) {
        let boat = play.boat.expect("a boat");
        let flat = quaternion(UP, PI - boat.heading);
        let side = rotate(flat, Vec3::new(1.0, 0.0, 0.0));
        let origin = boat.position + side * 1.2 + UP * 1.6;
        let blow = Blow { origin, forward: -side, side: -UP, reach: 2.7, start: 0.0, spread: 1.4 };
        assert!(play.cleave_boat(&blow), "the blade missed");
    }

    #[test]
    fn cut_afloat_both_halves_lie_on_the_bed_and_it_comes_back_whole() {
        let world = World::build(&Scene::Island, 7).unwrap();
        let mut play = Play::new(&world);
        play.sea_state(&Environment::default());
        let level = play.player.sea;
        play.float_boat(&world, 2.4);
        run(&mut play, &world, 4.0);
        assert!(play.boat.is_some_and(|b| b.afloat > 0.9));
        chop(&mut play);
        assert_eq!(hulls(&play).len(), 2);
        assert!(hulls(&play).iter().all(|part| part.floods && !part.caps.is_empty()));
        run(&mut play, &world, 20.0);
        let lying: Vec<Vec3> = hulls(&play)
            .iter()
            .map(|part| {
                let bed = world.terrain.height(part.position.x, part.position.z);
                assert!(part.resting, "still moving at {:?}", part.position);
                assert!(part.highest() < level - 0.4 && part.position.y - bed < 0.8, "top {} under {level}", part.highest());
                part.position
            })
            .collect();
        run(&mut play, &world, 5.0);
        assert!(hulls(&play).iter().zip(&lying).all(|(part, at)| part.position == *at));
        // Oars and splinters are still up.
        let parts = &play.wreck.as_ref().expect("wreck").parts;
        assert!(parts.iter().filter(|p| p.kind != Kind::Hull).all(|p| p.highest() > level - 0.4));
        // Nothing is left to row, and no sea is missing.
        assert!(!play.use_boat(&world));
        let camera = play.update(DT, &Controls::default(), &world);
        let live = play.live(&world, &camera, 0.0, true);
        assert_eq!(live.boat[0][3], 0.0);
        assert!(live.parts.len() <= crate::world::renderer::MAX_PARTS);
        // Hacked at again and again, it stays within its allowance.
        for i in 0..12 {
            let at = hulls(&play)[i % 2].position;
            let along = Vec3::new((i as f32).cos(), 0.0, (i as f32).sin());
            let blow = Blow { origin: at + along * 1.2 + UP * 1.2, forward: -along, side: -UP, reach: 2.7, start: 0.0, spread: 1.4 };
            play.cleave_boat(&blow);
        }
        assert!(play.wreck.as_ref().is_some_and(|w| w.instances().count() <= MAX_WRECK_INSTANCES));
        play.restart(&world);
        play.sea_state(&Environment::default());
        assert!(play.wreck.is_none() && play.boat.is_some_and(|b| !b.wrecked));
        play.float_boat(&world, 2.4);
        run(&mut play, &world, 3.0);
        assert!(play.boat.is_some_and(|b| b.afloat > 0.9));
        play.player.position = play.boat.expect("boat").position + Vec3::new(1.1, -0.9, 0.0);
        assert!(play.use_boat(&world));
        for _ in 0..300 {
            play.update(DT, &Controls { forward: 1.0, ..Controls::default() }, &world);
        }
        assert!(play.boat.is_some_and(|b| b.rowing() && b.velocity.length() > 0.8));
        // Cut from under her, she goes into the sea.
        chop(&mut play);
        run(&mut play, &world, 2.0);
        assert!(!play.aboard() && play.player.position.y < play.player.sea);
    }

    #[test]
    fn on_the_beach_the_halves_fall_apart_and_lie_there() {
        let world = World::build(&Scene::Island, 7).unwrap();
        let mut play = Play::new(&world);
        play.sea_state(&Environment { tide: Some(-0.5), ..Environment::default() });
        let start = play.boat.expect("a boat").position;
        chop(&mut play);
        run(&mut play, &world, 8.0);
        let halves = hulls(&play);
        assert_eq!(halves.len(), 2);
        for part in &halves {
            let sand = world.terrain.height(part.position.x, part.position.z);
            assert!(part.resting && part.position.y - sand < 0.8 && (part.position - start).length() < 4.0, "{:?} {sand}", part.position);
        }
        assert!((halves[0].position - halves[1].position).length() > 0.8);
    }
}
