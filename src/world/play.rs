//! Everything the player can do, independent of windows and keyboards: moving,
//! cutting and tea. The interactive loop and the scripted tour both drive this.

use std::f32::consts::{PI, TAU};

use crate::geometry::implicit::Vec3;
use super::boat::Boat;
use super::wreck::Wreck;
use super::camera::Camera;
use super::collide::Blow;
use super::holes::{Flight, Holes};
use super::hero::{Act, Hero, STRIKE_LENGTH, STRIKE_MOMENT, TEA_LENGTH};
use super::noise::smoothstep;
use super::player::{Controls, Follow, Player};
use super::renderer::{Environment, Live};
use super::sandbox::{Tool, Tools};
use super::scatter::{rotate, Instance};
use super::scenes::World;
use super::sunder::{Edit, Sunder};
use super::wildlife::Wildlife;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
/// A following cut may begin this long after the last one.
const CHAIN_AFTER: f32 = 0.3;
const REACH: f32 = 2.7;
const WAVE_SPEED: f32 = 46.0;
const WAVE_RANGE: f32 = 26.0;
/// How long the good of a bowl of tea lasts.
const WARMTH: f32 = 90.0;

/// Afterimages: how many, and the leading parts of the body they consist of.
const ECHOES: usize = 5;
const ECHO_PARTS: usize = 10;

/// A cut that has left the blade and keeps going.
#[derive(Clone, Debug)]
struct Wave {
    origin: Vec3,
    forward: Vec3,
    side: Vec3,
    travelled: f32,
    spared: Vec<u32>,
}

/// The player's side of the world.
pub struct Play {
    pub player: Player,
    pub hero: Hero,
    pub follow: Follow,
    pub sunder: Sunder,
    pub wildlife: Wildlife,
    pub boat: Option<Boat>,
    /// What her flight tore into the clouds.
    pub holes: Holes,
    /// Spade, bucket and castles.
    pub tools: Tools,
    /// What is left of it once cut.
    pub wreck: Option<Wreck>,
    act: Act,
    /// Which cut of the sequence comes next, and time since the last.
    combo: usize,
    rested: f32,
    queued: Option<bool>,
    landed: bool,
    /// The cut in progress throws a wave.
    casting: bool,
    waves: Vec<Wave>,
    /// The latest blast wave: centre, strength, age.
    shock: Option<(Vec3, f32, f32)>,
    /// Where her body was a moment ago, newest first.
    echoes: Vec<[Instance; ECHO_PARTS]>,
    echo_due: f32,
    echo_strength: f32,
    /// Seconds of warmth left in her from the last bowl of tea.
    pub warmth: f32,
    /// Where she stood before sitting down.
    entrance: (Vec3, f32),
}

impl Play {
    pub fn new(world: &World) -> Self {
        let player = Player::new(world.start.0, world.start.1);
        Self {
            follow: Follow::new(&player, player.heading, world.camera.fov),
            hero: world.hero.clone(),
            sunder: Sunder::new(world),
            wildlife: world.wildlife.clone(),
            boat: world.boat,
            holes: Holes::default(),
            tools: Tools::new(world),
            wreck: None,
            act: Act::None,
            combo: 0,
            rested: 0.0,
            queued: None,
            landed: false,
            casting: false,
            waves: Vec::new(),
            shock: None,
            echoes: Vec::new(),
            echo_due: 0.0,
            echo_strength: 0.0,
            warmth: 0.0,
            entrance: (player.position, player.heading),
            player,
        }
    }

    /// Back to the start, with everything whole again.
    pub fn restart(&mut self, world: &World) {
        self.sunder.restore(world);
        let sunder = std::mem::replace(&mut self.sunder, Sunder::new(world));
        let tools = self.tools.restored(world);
        *self = Self { sunder, tools, ..Self::new(world) };
    }

    /// Makes everything whole again and leaves her where she is.
    pub fn mend(&mut self, world: &World) {
        self.sunder.restore(world);
        self.wildlife = world.wildlife.clone();
    }

    pub fn drinking(&self) -> bool {
        matches!(self.act, Act::Tea { .. })
    }

    /// Asks for a cut; one asked for during another follows it. `far` throws
    /// the cut across the glade.
    pub fn slash(&mut self, far: bool) {
        if !self.drinking() && !self.aboard() {
            self.queued = Some(far);
        }
    }

    /// Picks up the spade and bucket, changes between them, or puts them down.
    pub fn take_tool(&mut self, tool: Tool, world: &World) {
        if !self.drinking() && !self.aboard() {
            self.tools.take(tool, &self.player, &world.terrain);
        }
    }

    /// The tool in use, if she has them with her.
    pub fn tool(&self) -> Option<Tool> {
        self.tools.held()
    }

    /// Digs with the spade; fills, pours or turns out the bucket. Goes on for as
    /// long as the button is `down`.
    pub fn use_tool(&mut self, down: bool) {
        self.tools.press(false, down);
    }

    /// Digs into the bucket; builds walls or decorates.
    pub fn alt_tool(&mut self, down: bool) {
        self.tools.press(true, down);
    }

    /// False if she can't dash just now.
    pub fn dash(&mut self, controls: &Controls) -> bool {
        if self.drinking() || self.aboard() {
            return false;
        }
        let (right, _, forward) = self.view().basis();
        let level = Vec3::new(self.follow.yaw.sin(), 0.0, -self.follow.yaw.cos());
        let ahead = if self.player.flying { forward } else { level };
        let wish = right * controls.right + ahead * controls.forward;
        self.player.dash(wish.normalized_or(ahead))
    }

    /// Whether tea can be had from here.
    pub fn near_tea(&self, world: &World) -> bool {
        let spoiled = world.pavilion.is_some_and(|id| self.sunder.is_cut(id));
        !spoiled && world.tea.is_some_and(|tea| (tea.seat - self.player.position).length() < 4.0)
    }

    /// Sits down to tea, or gets up from it.
    pub fn take_tea(&mut self, world: &World) {
        if let Act::Tea { t } = self.act {
            self.act = Act::Tea { t: t.max(TEA_LENGTH - 1.2) };
        } else if self.near_tea(world) {
            self.player.flying = false;
            self.entrance = (self.player.position, self.player.heading);
            self.act = Act::Tea { t: 0.0 };
            (self.queued, self.combo) = (None, 0);
        }
    }

    /// Whether she is in the boat, or getting in or out.
    pub fn aboard(&self) -> bool {
        self.boat.is_some_and(|boat| boat.occupied())
    }

    /// Climbs into the boat, or out of it. False if it is not to hand, so the
    /// same key can do something else.
    pub fn use_boat(&mut self, world: &World) -> bool {
        let free = self.act == Act::None && !self.tools.busy();
        let boards = self.boat.as_mut().is_some_and(|boat| free && boat.board(&self.player, &|x, z| world.terrain.surface(x, z), &self.sunder.colliders));
        // Rowing takes both hands: spade and bucket stay on the beach.
        if let Some(tool) = self.tools.held().filter(|_| boards) {
            self.tools.take(tool, &self.player, &world.terrain);
        }
        boards
    }

    /// Lets a blow fall on the boat or its pieces. True if it cut.
    pub fn cleave_boat(&mut self, blow: &Blow) -> bool {
        let level = self.player.sea;
        self.boat.as_mut().is_some_and(|boat| Wreck::strike(&mut self.wreck, boat, blow, &mut self.sunder, level))
    }

    /// The overhead cut, for the studies.
    pub fn cleave(&mut self) {
        self.slash(false);
        (self.combo, self.rested) = (2, 0.0);
    }

    /// Sets the boat afloat where the sea is `depth` deep.
    pub fn float_boat(&mut self, world: &World, depth: f32) {
        if let Some(boat) = &mut self.boat {
            boat.launch(&world.terrain, self.player.sea, depth);
        }
    }

    /// The tide, and the wind the boat's waves run before.
    pub fn sea_state(&mut self, environment: &Environment) {
        self.player.sea = environment.sea_level();
        if let Some(boat) = &mut self.boat {
            let (sin, cos) = environment.wind_heading.sin_cos();
            boat.weather = [cos, sin, environment.wind, environment.time];
        }
    }

    fn view(&self) -> Camera {
        Camera { position: self.player.position, yaw: self.follow.yaw, pitch: self.follow.pitch, fov: 1.0 }
    }

    /// Sets her down somewhere else, at rest.
    pub fn put(&mut self, position: Vec3, heading: f32, world: &World) {
        (self.act, self.queued) = (Act::None, None);
        self.player.flying = false;
        if let Some(boat) = &mut self.boat {
            boat.abandon();
        }
        (self.player.position, self.player.velocity) = (position, Vec3::ZERO);
        self.face(heading, world);
    }

    /// Advances everything by one frame and returns the follow camera's view.
    /// Turns the character, and the camera behind her, to a compass heading.
    pub fn face(&mut self, heading: f32, world: &World) {
        self.player.heading = heading;
        self.follow = Follow::new(&self.player, heading, world.camera.fov);
    }

    /// Tears holes into the clouds of this moment where she flies through them.
    pub fn part_clouds(&mut self, environment: &Environment, world: &World) {
        let player = &self.player;
        self.holes.update(&world.clouds, environment, player.position + UP * 0.9, player.velocity, player.dashing());
    }

    pub fn update(&mut self, dt: f32, controls: &Controls, world: &World) -> Camera {
        self.warmth = (self.warmth - dt).max(0.0);
        self.player.vigour = 1.0 + 0.25 * smoothstep(0.0, 4.0, self.warmth);
        if let Act::Tea { t } = self.act {
            self.sit(dt, t, world);
        } else if !self.aboard() {
            // She stands still for the length of a stroke.
            let still = Controls::default();
            let controls = if self.tools.busy() { &still } else { controls };
            self.player.update(dt, controls, &self.view(), &world.terrain, &self.sunder.colliders);
            self.fight(dt, world);
        }
        let (view, free) = (self.view(), self.act == Act::None);
        let boating = self.boat.as_mut().and_then(|boat| boat.tick(dt, &mut self.player, controls, &view, &world.terrain, &self.sunder.colliders, free));
        self.travel(dt, world);
        self.sunder.update(dt, &world.terrain, self.player.sea);
        if let (Some(wreck), Some(boat)) = (&mut self.wreck, &self.boat) {
            wreck.update(dt, self.player.sea, boat.weather, &|x, z| world.terrain.surface(x, z));
        }
        self.wildlife.update(dt, &world.terrain, &self.sunder.colliders, Some(&self.player));
        self.tools.update(dt, &mut self.player, (self.follow.yaw, self.follow.pitch), world, &self.sunder.colliders);
        self.hero.work = self.tools.work(&self.player);
        let tea = world.tea.as_ref().filter(|_| !world.pavilion.is_some_and(|id| self.sunder.is_cut(id)));
        self.hero.animate(dt, &self.player, (self.follow.yaw, self.follow.pitch), boating.unwrap_or(self.act), tea, &world.terrain);
        self.tools.place(&self.player, self.hero.fists());
        self.shake(dt);
        let stoop = if self.drinking() { 0.62 } else if self.aboard() { 0.4 } else { self.player.stoop };
        // Farther back at sea, to see the water round the boat.
        let haul = self.boat.filter(Boat::rowing).map_or(0.0, |boat| 2.0 * boat.afloat);
        self.follow.haul += (haul - self.follow.haul) * (1.0 - (-1.5 * dt).exp());
        self.follow.stoop += (stoop - self.follow.stoop) * (1.0 - (-2.5 * dt).exp());
        let mut camera = self.follow.update(dt, &self.player, &world.terrain, &self.sunder.colliders);
        // The view rocks a little with the hull.
        if let Some(boat) = self.boat.filter(Boat::rowing) {
            let heel = boat.heel().sin();
            camera.position = camera.position + camera.basis().0 * (0.35 * heel);
            camera.pitch += 0.03 * heel;
        }
        camera
    }

    /// Blast waves and afterimages: what inhuman speed does to its surroundings.
    fn shake(&mut self, dt: f32) {
        let quake = std::mem::take(&mut self.player.quake);
        if quake > 0.0 {
            self.shock = Some((self.player.position, quake, 0.0));
            if self.player.gait == super::player::Gait::Ground && quake > 0.45 {
                self.sunder.burst(self.player.position + UP * 0.1, quake);
            }
        }
        self.shock = self.shock.map(|(at, strength, age)| (at, strength, age + dt)).filter(|(_, _, age)| *age < 1.6);
        let rush = smoothstep(17.0, 30.0, self.player.velocity.length()) * if self.player.flying { 0.0 } else { 1.0 };
        let wanted = if self.player.dashing() { 1.0 } else { rush };
        self.echo_strength += (wanted - self.echo_strength) * (1.0 - (-dt * if wanted > self.echo_strength { 30.0 } else { 5.0 }).exp());
        self.echo_due -= dt;
        if self.echo_due <= 0.0 {
            // Evenly spaced in time, so they string out with speed.
            self.echo_due = 0.035;
            self.echoes.insert(0, std::array::from_fn(|part| self.hero.parts()[part]));
            self.echoes.truncate(ECHOES);
        }
    }

    fn sit(&mut self, dt: f32, t: f32, world: &World) {
        let Some(tea) = world.tea else {
            self.act = Act::None;
            return;
        };
        let near = smoothstep(0.0, 0.9, t);
        let turn = (tea.yaw - self.entrance.1 + PI).rem_euclid(TAU) - PI;
        self.player.position = self.entrance.0.lerp(tea.seat, near) + UP * (0.12 * (near * PI).sin());
        self.player.heading = (self.entrance.1 + turn * near).rem_euclid(TAU);
        self.player.velocity = Vec3::ZERO;
        self.player.gait = super::player::Gait::Ground;
        if t < 10.0 && t + dt >= 10.0 {
            self.warmth = WARMTH;
        }
        self.act = if t + dt < TEA_LENGTH { Act::Tea { t: t + dt } } else { Act::None };
    }

    fn fight(&mut self, dt: f32, world: &World) {
        self.rested += dt;
        if self.rested > 1.1 {
            self.combo = 0;
        }
        let ready = match self.act {
            Act::Strike { t, .. } => t > CHAIN_AFTER,
            _ => true,
        };
        if let Some(far) = self.queued.filter(|_| ready) {
            self.queued = None;
            let (right, up, forward) = self.view().basis();
            // Right to left and falling; back again and rising; then overhead.
            let side = match self.combo % 3 {
                0 => -right * 0.93 - up * 0.36,
                1 => right * 0.95 - up * 0.1,
                _ => right * -0.42 - up * 0.91,
            };
            self.act = Act::Strike { t: 0.0, forward, side: side.normalized_or(right) };
            (self.landed, self.casting, self.rested) = (false, far, 0.0);
            self.combo += 1;
        }
        let Act::Strike { t, forward, side } = self.act else { return };
        self.player.heading = self.follow.yaw.rem_euclid(TAU);
        if !self.landed && t + dt >= STRIKE_MOMENT {
            self.landed = true;
            // A cut made out of a dash carries farther.
            let reach = if self.player.dashing() { REACH * 1.6 } else { REACH };
            let origin = self.player.position + UP * 1.25;
            let blow = Blow { origin, forward, side, reach, start: 0.0, spread: 1.25 };
            let mut spared = Vec::new();
            let bites = self.sunder.strike_except(world, &blow, &mut spared);
            self.wildlife.strike(&blow, &bites);
            // Marked so that the travelling cut does not part it again.
            if self.cleave_boat(&blow) {
                spared.push(u32::MAX);
            }
            if self.casting {
                self.waves.push(Wave { origin, forward, side, travelled: 1.4, spared });
            }
        }
        self.act = if t + dt < STRIKE_LENGTH { Act::Strike { t: t + dt, forward, side } } else { Act::None };
    }

    fn travel(&mut self, dt: f32, world: &World) {
        let mut waves = std::mem::take(&mut self.waves);
        for wave in &mut waves {
            let next = wave.travelled + WAVE_SPEED * dt;
            let blow = Blow {
                origin: wave.origin, forward: wave.forward, side: wave.side,
                reach: next, start: wave.travelled, spread: wave_spread(next),
            };
            let bites = self.sunder.strike_except(world, &blow, &mut wave.spared);
            self.wildlife.strike(&blow, &bites);
            if !wave.spared.contains(&u32::MAX) && self.cleave_boat(&blow) {
                wave.spared.push(u32::MAX);
            }
            wave.travelled = next;
        }
        waves.retain(|wave| wave.travelled < WAVE_RANGE);
        self.waves = waves;
    }

    /// The light she gives off: position and strength.
    pub fn heart(&self) -> (Vec3, f32) {
        (self.hero.heart(&self.player), 0.32 + 0.4 * smoothstep(0.0, 6.0, self.warmth))
    }

    /// Everything the renderer needs to know for this frame.
    pub fn live(&self, world: &World, camera: &Camera, time: f32, visible: bool) -> Live {
        let mut parts = Vec::new();
        parts.extend(self.hero.parts().iter().map(|part| Instance {
            flags: part.flags | if visible { 0 } else { Instance::HIDDEN },
            ..*part
        }));
        parts.extend((0..2).map(|index| match self.waves.get(index) {
            Some(wave) => self.hero.crescent(wave.origin + wave.forward * wave.travelled, wave.forward, wave.side, wave.travelled * wave_spread(wave.travelled)),
            None => Instance { flags: Instance::HIDDEN, ..Instance::default() },
        }));
        let haunted = visible && self.echo_strength > 0.05;
        for (age, echo) in self.echoes.iter().enumerate() {
            // The ghost's top byte is its opacity.
            let opacity = (self.echo_strength * (0.6 - 0.11 * age as f32) * 255.0) as u32;
            let flags = if haunted { Instance::GHOST | Instance::MOVING | opacity << Instance::SHAKE_SHIFT } else { Instance::HIDDEN };
            parts.extend(echo.iter().map(|part| Instance { flags, ..*part }));
        }
        parts.extend(self.wildlife.instances());
        parts.extend(self.boat.iter().flat_map(|boat| boat.instances(self.player.sea)));
        parts.extend(self.tools.instances());
        parts.extend(self.wreck.iter().flat_map(Wreck::instances));
        parts.extend(self.sunder.instances());
        Live {
            shock: self.shock.map(|(at, strength, age)| {
                let travelled = 22.0 * strength.sqrt() * (1.0 - (-2.2 * age).exp());
                [at.x, at.y, at.z, travelled]
            }),
            lights: world.lights(camera, time, Some(self.heart()), Some(&self.sunder)),
            parts,
            holes: self.holes.list(),
            // Aboard, her speed is the boat's: no spray at her feet.
            hero: Some([self.player.position.x, self.player.position.y, self.player.position.z, if self.aboard() { 0.0 } else { self.player.velocity.length() }]),
            boat: self.wreck.as_ref().map_or_else(
                || self.boat.map_or([[0.0; 4]; 4], |boat| boat.uniform(self.player.sea)),
                Wreck::uniform,
            ),
        }
    }

    pub fn edits(&mut self) -> Vec<Edit> {
        let mut edits = self.sunder.edits();
        edits.append(&mut self.tools.edits());
        edits
    }
}

/// Half-angle of a thrown cut: it widens to about three metres and stays there.
fn wave_spread(distance: f32) -> f32 {
    (1.6 / distance.max(1.0)).min(1.0)
}

/// One instruction of the scripted tour.
#[derive(Clone, Copy, Debug)]
enum Cue {
    /// Have tea, filmed from the guest's side.
    Tea,
    /// Run until this close to a point.
    Approach(Vec3, f32),
    /// Cut towards a point, near or far.
    Slash(Vec3, bool),
    /// Keep looking at a point.
    Watch(Vec3, f32),
    Dash,
    /// Sprint until the world blurs.
    Surge(f32),
    /// A charged jump, and the landing.
    Vault,
    /// Run, jump and glide.
    Leap(f32),
    Soar,
    /// Up through a cloud, and back for a look at the hole.
    Pierce(Flight),
}

/// Plays through what the engine can do, for headless films.
pub struct Tour {
    pub play: Play,
    clock: f32,
    script: Vec<Cue>,
    cue: usize,
    since: f32,
}

impl Tour {
    pub const STEP: f32 = 1.0 / 60.0;

    pub fn new(world: &World) -> Self {
        let mut script = Vec::new();
        let mut play = Play::new(world);
        if let Some(tea) = world.tea {
            script.push(Cue::Tea);
            play.player.position = tea.seat + rotate([0.0, (-tea.yaw * 0.5).sin(), 0.0, (-tea.yaw * 0.5).cos()], Vec3::new(0.35, 0.0, 0.7));
            play.follow = Follow::new(&play.player, tea.yaw + 2.55, world.camera.fov);
        }
        if let [tree, rock, far_rock] = world.dummies[..] {
            script.extend([
                Cue::Watch(tree, 0.9),
                Cue::Approach(tree, 1.75),
                Cue::Slash(tree + UP * 1.1, false),
                Cue::Watch(tree + UP * 1.6, 3.6),
                Cue::Approach(rock, 2.35),
                Cue::Slash(rock + UP * 0.55, false),
                Cue::Slash(rock + UP * 0.55, false),
                Cue::Watch(rock + UP * 0.4, 2.2),
                Cue::Slash(far_rock + UP * 0.35, true),
                Cue::Watch(far_rock + UP * 0.3, 1.8),
                Cue::Dash,
            ]);
        }
        script.extend([Cue::Vault, Cue::Surge(3.6), Cue::Leap(5.0), Cue::Soar]);
        Self { play, clock: 0.0, script, cue: 0, since: 0.0 }
    }

    /// A flight up through the nearest cloud, and how long there is to see.
    pub fn pierce(world: &World, environment: &Environment) -> Option<(Self, f32)> {
        let mut play = Play::new(world);
        let flight = Flight::plan(&world.clouds, environment)?;
        play.player.position = flight.start();
        let (yaw, pitch) = flight.heading(play.player.position, 0.0);
        play.player.toggle_flight();
        play.player.heading = yaw;
        play.follow = Follow::new(&play.player, yaw, world.camera.fov);
        play.follow.pitch = pitch;
        Some((Self { play, clock: 0.0, script: vec![Cue::Pierce(flight)], cue: 0, since: 0.0 }, flight.length()))
    }

    pub fn clock(&self) -> f32 {
        self.clock
    }

    fn look_at(&mut self, target: Vec3, rate: f32) {
        let eye = self.play.player.position + UP * 1.5;
        let to = target - eye;
        let ease = 1.0 - (-rate * Self::STEP).exp();
        let wanted = to.x.atan2(-to.z);
        let turn = (wanted - self.play.follow.yaw + PI).rem_euclid(TAU) - PI;
        let pitch = to.y.atan2((to.x * to.x + to.z * to.z).sqrt()).clamp(-0.7, 0.5);
        self.play.follow.turn(turn * ease, (pitch - self.play.follow.pitch) * ease);
    }

    /// How far she could run in a direction before something stands in the way.
    fn open_run(&self, world: &World, yaw: f32, reach: f32) -> f32 {
        let start = self.play.player.position;
        let forward = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
        let mut travelled = 0.8;
        while travelled < reach {
            let p = start + forward * travelled;
            let ground = world.terrain.height(p.x, p.z);
            let blocked = self.play.sunder.colliders.touch(Vec3::new(p.x, ground + 1.0, p.z), 0.55).is_some();
            if blocked || ground < 1.0 {
                break;
            }
            travelled += 0.6;
        }
        travelled
    }

    /// Steers towards the most open ground within `spread` of straight ahead.
    fn steer(&mut self, world: &World, spread: f32, rate: f32) {
        let ahead = self.play.follow.yaw;
        let score = |turn: f32| self.open_run(world, ahead + turn, 45.0) - 9.0 * turn.abs() / spread.max(1.0);
        let turn = (-24..=24)
            .map(|step| step as f32 / 24.0 * spread)
            .map(|turn| (score(turn), turn))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(0.0, |best| best.1);
        self.play.follow.turn(turn * (1.0 - (-rate * Self::STEP).exp()), 0.0);
    }

    /// Advances one [`Self::STEP`] and returns the view.
    pub fn advance(&mut self, world: &World) -> Camera {
        let t = self.since;
        let first = t == 0.0;
        let mut controls = Controls::default();
        let done = match self.script[self.cue] {
            Cue::Tea => {
                if first {
                    self.play.take_tea(world);
                }
                self.play.follow.zoom = 2.6 - 0.95 * smoothstep(1.0, 8.0, t);
                self.play.follow.turn(0.06 * Self::STEP, (-0.2 - self.play.follow.pitch) * 0.02);
                !self.play.drinking()
            }
            Cue::Watch(target, seconds) => {
                self.play.follow.zoom += (4.6 - self.play.follow.zoom) * 0.03;
                self.look_at(target, 3.0);
                t > seconds
            }
            Cue::Approach(target, distance) => {
                self.look_at(target + UP * 0.9, 5.0);
                let to = target - self.play.player.position;
                let gap = (to.x * to.x + to.z * to.z).sqrt();
                controls.forward = if t > 0.35 { 1.0 } else { 0.0 };
                controls.stroll = gap < distance + 1.6;
                gap < distance || t > 6.0
            }
            Cue::Slash(target, far) => {
                self.look_at(target, 14.0);
                if t < 0.3 && t + Self::STEP >= 0.3 {
                    self.play.slash(far);
                }
                t > 0.72
            }
            Cue::Dash => {
                if first {
                    self.play.follow.turn(1.9, 0.0);
                    self.play.dash(&Controls { forward: 1.0, ..controls });
                }
                controls.forward = 1.0;
                controls.sprint = true;
                t > 1.4
            }
            Cue::Surge(seconds) => {
                // Look around for a way first, then keep to it.
                let away = t > 0.6;
                self.steer(world, if away { 0.7 } else { PI }, if away { 9.0 } else { 5.0 });
                controls.forward = if away { 1.0 } else { 0.0 };
                controls.sprint = away;
                self.play.follow.pitch += (-0.16 - self.play.follow.pitch) * 0.03;
                self.play.follow.zoom += (3.6 - self.play.follow.zoom) * 0.03;
                t > seconds
            }
            Cue::Vault => {
                // Wind up, then straight into the sky.
                controls.stroll = t > 0.7;
                controls.jump = t > 1.75 && t < 1.9;
                self.play.follow.pitch += (if t < 3.0 { -0.05 } else { -0.45 } - self.play.follow.pitch) * 0.03;
                t > 6.4
            }
            Cue::Leap(seconds) => {
                controls.forward = 1.0;
                controls.sprint = true;
                controls.jump = !(0.15..=0.6).contains(&t);
                t > seconds
            }
            Cue::Soar => {
                if first {
                    self.play.player.toggle_flight();
                }
                controls.forward = 1.0;
                controls.climb = if t < 2.6 { 0.8 } else { 0.0 };
                controls.sprint = t > 4.0;
                self.play.follow.turn(0.13 * Self::STEP, (if t < 3.0 { 0.1 } else { -0.15 } - self.play.follow.pitch) * 0.02);
                false
            }
            Cue::Pierce(flight) => {
                let (yaw, pitch) = flight.heading(self.play.player.position, t);
                (self.play.follow.yaw, self.play.follow.pitch) = (yaw, pitch);
                controls.sprint = flight.under_way(self.play.player.position, t);
                controls.forward = if controls.sprint { 1.0 } else { 0.0 };
                self.since += Self::STEP;
                self.clock += Self::STEP;
                let own = self.play.update(Self::STEP, &controls, world);
                return flight.camera(self.play.player.position, t, own, &world.terrain);
            }
        };
        self.since += Self::STEP;
        if done {
            (self.cue, self.since) = (self.cue + 1, 0.0);
        }
        self.clock += Self::STEP;
        self.play.update(Self::STEP, &controls, world)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::scenes::Scene;
    use crate::world::tree::Species;
    use crate::world::scatter::unrotate;

    fn stand_before(world: &World, distance: f32) -> Play {
        let mut play = Play::new(world);
        play.player = Player::new(Vec3::new(0.0, world.terrain.height(0.0, distance), distance), 0.0);
        play.follow = Follow::new(&play.player, 0.0, 1.0);
        play.follow.pitch = 0.0;
        play
    }

    fn run(play: &mut Play, world: &World, seconds: f32) {
        for _ in 0..(seconds * 60.0) as usize {
            play.update(1.0 / 60.0, &Controls::default(), world);
        }
    }

    #[test]
    fn a_felled_tree_topples_comes_to_rest_and_can_be_restored() {
        let world = World::build(&Scene::Specimen(Species::Birch), 7).unwrap();
        let mut play = stand_before(&world, 1.5);
        play.slash(false);
        run(&mut play, &world, 0.6);
        assert!(play.sunder.is_cut(0), "the blade missed");
        assert_eq!(play.sunder.pieces(), 1);
        let standing = play.sunder.instances().next().unwrap();
        run(&mut play, &world, 12.0);
        let lying = play.sunder.instances().next().unwrap();
        let up = |instance: &Instance| rotate(instance.rotation, UP).y;
        assert!(up(&standing) > 0.9 && up(&lying) < 0.45, "{} then {}", up(&standing), up(&lying));
        assert!(lying.position.iter().all(|c| c.is_finite()));
        assert!(play.edits().len() > 3);
        play.restart(&world);
        assert!(!play.sunder.is_cut(0) && play.sunder.pieces() == 0);
        assert!(play.edits().iter().any(|edit| matches!(edit, Edit::Instance(0, original) if *original == world.instances[0])));
    }

    /// However long it goes on, records and cross-sections are recycled.
    #[test]
    fn a_cut_branch_falls_to_the_ground_and_the_tree_stands() {
        let world = World::build(&Scene::Specimen(Species::Oak), 7).unwrap();
        let mut play = Play::new(&world);
        let tree = world.instances[0];
        let foot = Vec3::new(tree.position[0], tree.position[1], tree.position[2]);
        let crate::world::collide::Shape::Limbs(limbs) = play.sunder.colliders.shape(tree.root).clone() else { panic!("not a tree") };
        let limb = limbs.iter()
            .filter(|limb| (0.01..0.2).contains(&limb.share) && limb.from.y > 2.0 && limb.radii.0 > 0.03)
            .max_by(|a, b| a.share.total_cmp(&b.share))
            .expect("an oak has branches");
        let along = (limb.to - limb.from).normalized_or(UP);
        let forward = along.any_perpendicular();
        let middle = foot + rotate(tree.rotation, limb.from.lerp(limb.to, 0.5)) * tree.scale;
        let turn = |v: Vec3| rotate(tree.rotation, v);
        let blow = Blow { origin: middle - turn(forward), forward: turn(forward), side: turn(along.cross(forward)), reach: 1.6, start: 0.0, spread: 0.5 };
        assert!(!play.sunder.strike(&world, &blow).is_empty(), "the blade missed");
        assert_eq!(play.sunder.pieces(), 1);
        let before = play.sunder.instances().next().unwrap();
        run(&mut play, &world, 8.0);
        let after = play.sunder.instances().next().unwrap();
        // Follow the middle of the cut limb, wherever the piece's origin is.
        let place = |piece: &Instance| Vec3::new(piece.position[0], piece.position[1], piece.position[2]);
        let held = unrotate(before.rotation, middle - place(&before)) * before.scale.recip();
        let landed = place(&after) + rotate(after.rotation, held) * after.scale;
        let height = landed.y - world.terrain.height(landed.x, landed.z);
        assert!(landed.y < middle.y - 1.0 && height < 1.5, "the branch hung in the air: {middle:?} to {landed:?}");
        // What is left is still rooted where it grew.
        assert!(play.sunder.is_cut(0));
        assert!(play.edits().iter().any(|edit| matches!(edit, Edit::Instance(0, rest) if rest.position == tree.position && rest.rotation == tree.rotation)));
    }

    #[test]
    fn cutting_never_runs_out() {
        let world = World::build(&Scene::Stress(60), 5).unwrap();
        let mut sunder = Sunder::new(&world);
        let mut parted = 0;
        for round in 0..4 {
            for instance in &world.instances {
                let [x, y, z] = instance.position;
                let height = 0.7 + 0.5 * round as f32;
                let blow = Blow {
                    origin: Vec3::new(x + 1.6, y + height, z), forward: Vec3::new(-1.0, 0.0, 0.0),
                    side: Vec3::new(0.0, -0.2, 1.0).normalized_or(UP), reach: 2.7, start: 0.0, spread: 1.25,
                };
                parted += usize::from(!sunder.strike(&world, &blow).is_empty());
                for _ in 0..4 {
                    sunder.update(1.0 / 30.0, &world.terrain, 0.0);
                }
                for edit in sunder.edits() {
                    if let Edit::Node(index, _) = edit {
                        assert!((index as usize) < world.nodes.len() && index >= world.cut_base);
                    }
                }
            }
        }
        assert!(parted > 150, "{parted}");
    }

    #[test]
    fn sprints_surge_and_charged_jumps_clear_the_forest() {
        let world = World::build(&Scene::Specimen(Species::Bush), 7).unwrap();
        let mut play = stand_before(&world, 200.0);
        for _ in 0..200 {
            play.update(1.0 / 60.0, &Controls { forward: 1.0, sprint: true, ..Controls::default() }, &world);
        }
        assert!(play.player.speed() > 33.0, "{}", play.player.speed());
        run(&mut play, &world, 1.5);
        let floor = play.player.position.y;
        for _ in 0..70 {
            play.update(1.0 / 60.0, &Controls { stroll: true, ..Controls::default() }, &world);
        }
        let mut highest = 0.0f32;
        for frame in 0..400 {
            play.update(1.0 / 60.0, &Controls { jump: frame < 6, ..Controls::default() }, &world);
            highest = highest.max(play.player.position.y - floor);
        }
        assert!(highest > 30.0, "{highest}");
        assert!((play.player.position.y - floor).abs() < 1.0);
    }

    #[test]
    fn a_dash_covers_ground_and_stops() {
        let world = World::build(&Scene::Specimen(Species::Bush), 7).unwrap();
        let mut play = stand_before(&world, 40.0);
        run(&mut play, &world, 0.3);
        play.dash(&Controls::default());
        run(&mut play, &world, 1.0);
        let gone = 40.0 - play.player.position.z;
        assert!((9.0..16.0).contains(&gone), "{gone}");
        assert!(play.player.speed() < 0.2);
    }
}
