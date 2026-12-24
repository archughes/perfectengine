//! The playable character's body: walking, running, jumping, gliding, swimming
//! and flying, plus the camera that follows it. How it looks is `hero.rs`.

use crate::geometry::implicit::Vec3;
use super::camera::Camera;
use super::collide::Colliders;
use super::noise::smoothstep;
use super::terrain::Terrain;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const GRAVITY: f32 = 19.0;
const WALK_SPEED: f32 = 2.3;
const RUN_SPEED: f32 = 6.2;
const SPRINT_SPEED: f32 = 10.5;
/// A sprint keeps building up to this, ten times faster than anyone should.
const SURGE_SPEED: f32 = 38.0;
const SURGE_TIME: f32 = 2.6;
const SWIM_SPEED: f32 = 3.2;
const FLY_SPEED: f32 = 15.0;
const FLY_FAST: f32 = 48.0;
const JUMP_SPEED: f32 = 7.4;
/// Fully charged, or out of a full surge: some forty metres up.
const MIGHTY_JUMP: f32 = 38.0;
const CHARGE_TIME: f32 = 0.9;
const DASH_SPEED: f32 = 68.0;
const DASH_TIME: f32 = 0.17;
const GLIDE_SINK: f32 = 2.2;
const GLIDE_SPEED: f32 = 11.0;
pub const RADIUS: f32 = 0.27;
pub const HEIGHT: f32 = 1.68;
/// Eye level, which the camera follows.
const EYES: f32 = 1.55;
/// How far she can duck.
const LOWEST: f32 = 0.6;
/// Ground steeper than this normal cannot be stood on.
const STEEPEST: f32 = 0.55;
/// How deep the feet hang while afloat.
const DRAUGHT: f32 = 1.15;
/// Leaving the ground this recently still counts as standing on it.
const COYOTE_TIME: f32 = 0.12;

/// A jump asked for this long before landing is made on landing.
const JUMP_BUFFER: f32 = 0.13;

/// What the player is asking for this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
    /// Rightwards and forwards relative to the view, each in [-1, 1].
    pub right: f32,
    pub forward: f32,
    /// Up and down while flying, in [-1, 1].
    pub climb: f32,
    /// Held: jumps from the ground, glides while falling.
    pub jump: bool,
    pub sprint: bool,
    pub stroll: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gait {
    Ground,
    Air,
    Glide,
    Swim,
    Fly,
}

#[derive(Clone, Debug)]
pub struct Player {
    /// Between the feet.
    pub position: Vec3,
    pub velocity: Vec3,
    /// Direction the body faces, as a camera yaw.
    pub heading: f32,
    /// Smoothed rate of turn in radians per second; drives banking.
    pub turning: f32,
    pub gait: Gait,
    pub flying: bool,
    /// Up axis of whatever is underfoot.
    pub ground: Vec3,
    /// Speed of the last landing, fading out; the legs absorb it.
    pub impact: f32,
    /// Seconds of dash left, and where to.
    dash: f32,
    thrust: Vec3,
    /// Seconds until the next dash.
    recovery: f32,
    /// Multiplies running speed; tea does wonders.
    pub vigour: f32,
    /// 0 for an ordinary sprint, 1 at full surge.
    pub surge: f32,
    /// How far a standing jump is wound up, in [0, 1].
    pub charge: f32,
    /// Take-offs and landings strong enough to shake the ground, since last asked.
    pub quake: f32,
    /// How far she has to duck, in metres.
    pub stoop: f32,
    airborne: f32,
    jump_held: bool,
    /// Seconds for which a jump asked for a little too early still counts.
    jump_due: f32,
    /// Height of the sea, which the tide moves.
    pub sea: f32,
}

impl Player {
    pub fn new(position: Vec3, heading: f32) -> Self {
        Self {
            position,
            velocity: Vec3::ZERO,
            heading,
            turning: 0.0,
            gait: Gait::Ground,
            flying: false,
            ground: UP,
            impact: 0.0,
            dash: 0.0,
            thrust: Vec3::ZERO,
            recovery: 0.0,
            vigour: 1.0,
            surge: 0.0,
            charge: 0.0,
            quake: 0.0,
            stoop: 0.0,
            airborne: 0.0,
            jump_held: false,
            jump_due: 0.0,
            sea: 0.0,
        }
    }

    pub fn speed(&self) -> f32 {
        (self.velocity.x * self.velocity.x + self.velocity.z * self.velocity.z).sqrt()
    }

    /// How far she has to duck under the roof of a tunnel, in metres.
    fn duck(&mut self, terrain: &Terrain) {
        let room = terrain.sand.cave.headroom(terrain, self.position, HEIGHT + 0.1);
        self.stoop += ((HEIGHT + 0.1 - room).clamp(0.0, LOWEST) - self.stoop) * 0.2;
        if self.stoop < 1.0e-3 {
            self.stoop = 0.0;
        }
        for height in [0.35, 0.7, 1.0] {
            self.position = self.position + terrain.sand.cave.press(terrain, self.position + UP * height, RADIUS);
        }
    }

    pub fn dashing(&self) -> bool {
        self.dash > 0.0
    }

    /// Covers a dozen metres in the blink of an eye. False if it is too soon
    /// after the last one.
    pub fn dash(&mut self, direction: Vec3) -> bool {
        let ready = self.recovery <= 0.0;
        if ready {
            self.thrust = direction.normalized_or(-UP) * DASH_SPEED;
            (self.dash, self.recovery) = (DASH_TIME, 0.45);
        }
        ready
    }

    pub fn toggle_flight(&mut self) {
        self.flying = !self.flying;
        if self.flying && self.gait == Gait::Ground {
            self.velocity.y = self.velocity.y.max(5.0);
        }
    }

    pub fn update(&mut self, dt: f32, controls: &Controls, view: &Camera, terrain: &Terrain, colliders: &Colliders) {
        if dt <= 0.0 {
            return;
        }
        // Never move farther than a body radius between collision checks.
        let fastest = self.velocity.length().max(if self.dash > 0.0 { DASH_SPEED } else { 0.0 }) + 8.0;
        let steps = (fastest * dt / (RADIUS * 0.8)).ceil().clamp(1.0, 64.0);
        for _ in 0..steps as usize {
            self.step(dt / steps, controls, view, terrain, colliders);
        }
    }

    fn step(&mut self, dt: f32, controls: &Controls, view: &Camera, terrain: &Terrain, colliders: &Colliders) {
        let (right, _, forward) = view.basis();
        let flat = Vec3::new(view.yaw.sin(), 0.0, -view.yaw.cos());
        let length = (controls.right * controls.right + controls.forward * controls.forward).sqrt().max(1.0);
        let (sideways, ahead) = (controls.right / length, controls.forward / length);
        let approach = |rate: f32| 1.0 - (-rate * dt).exp();
        let was = self.gait;
        let depth = self.sea - self.position.y;
        self.jump_due = if self.flying { 0.0 } else if controls.jump && !self.jump_held { JUMP_BUFFER } else { self.jump_due - dt };

        if self.flying {
            self.gait = Gait::Fly;
            let wish = right * sideways + forward * ahead + UP * controls.climb;
            let wish = wish * if controls.sprint { FLY_FAST } else { FLY_SPEED };
            self.velocity = self.velocity + (wish - self.velocity) * approach(if wish == Vec3::ZERO { 2.6 } else { 2.0 });
        } else {
            let wish = right * sideways + flat * ahead;
            let grounded = was == Gait::Ground;
            if depth > DRAUGHT * 0.8 && (!grounded || terrain.height(self.position.x, self.position.z) < self.sea - DRAUGHT) {
                self.gait = Gait::Swim;
            } else if was == Gait::Swim {
                self.gait = Gait::Air;
            }
            match self.gait {
                Gait::Swim => {
                    let wish = wish * if controls.sprint { SWIM_SPEED * 1.7 } else { SWIM_SPEED };
                    let k = approach(2.5);
                    self.velocity.x += (wish.x - self.velocity.x) * k;
                    self.velocity.z += (wish.z - self.velocity.z) * k;
                    // A damped spring towards the floating depth.
                    let buoyancy = (depth - DRAUGHT).clamp(-0.4, 1.5) * 22.0 - self.velocity.y * 5.0;
                    self.velocity.y += buoyancy * dt;
                    if self.jump_due > 0.0 && depth < DRAUGHT + 0.25 {
                        self.jump_due = 0.0;
                        self.velocity.y = JUMP_SPEED * 0.8;
                        self.gait = Gait::Air;
                    }
                }
                Gait::Ground => {
                    let running = controls.sprint && wish != Vec3::ZERO && depth < 0.3;
                    self.surge = (self.surge + dt * if running { 1.0 / SURGE_TIME } else { -2.5 }).clamp(0.0, 1.0);
                    let winding = controls.stroll && wish == Vec3::ZERO;
                    self.charge = (self.charge + dt * if winding { 1.0 / CHARGE_TIME } else { -4.0 }).clamp(0.0, 1.0);
                    let speed = if controls.sprint { SPRINT_SPEED + (SURGE_SPEED - SPRINT_SPEED) * smoothstep(0.1, 1.0, self.surge) } else if controls.stroll { WALK_SPEED } else { RUN_SPEED } * self.vigour;
                    // Wading, and climbing steep ground, are slower.
                    let drag = 1.0 - (0.6 * smoothstep(0.2, DRAUGHT, depth)).max(0.55 * smoothstep(0.05, 0.3, self.stoop));
                    let uphill = 1.0 - 0.45 * (-wish.dot(self.ground)).clamp(0.0, 1.0);
                    let wish = wish * (speed * drag * uphill);
                    // Turning back on the spot takes hardly longer than setting off.
                    let k = approach(if wish == Vec3::ZERO { 12.0 } else if wish.dot(self.velocity) < 0.0 { 15.0 } else { 12.0 });
                    self.velocity.x += (wish.x - self.velocity.x) * k;
                    self.velocity.z += (wish.z - self.velocity.z) * k;
                    self.velocity.y = 0.0;
                }
                _ => {
                    // A tap just before landing asks for a jump, not for the cape.
                    let gliding = controls.jump && self.jump_due <= 0.0 && self.velocity.y < -0.5 && self.airborne > 0.25;
                    // Momentum survives a leap; let go of sprint and it fades.
                    self.surge = (self.surge - dt * if controls.sprint { 0.05 } else { 0.6 }).max(0.0);
                    self.gait = if gliding { Gait::Glide } else { Gait::Air };
                    let speed = if gliding { GLIDE_SPEED + 24.0 * self.surge } else { RUN_SPEED.max(self.speed()) };
                    let wish = wish * speed;
                    let k = approach(if gliding { 1.6 } else { 2.8 });
                    if wish != Vec3::ZERO || gliding {
                        self.velocity.x += (wish.x - self.velocity.x) * k;
                        self.velocity.z += (wish.z - self.velocity.z) * k;
                    }
                    if gliding {
                        self.velocity.y += (-GLIDE_SINK - self.velocity.y) * approach(5.0);
                    } else {
                        self.velocity.y -= GRAVITY * dt;
                    }
                }
            }
            if self.jump_due > 0.0 && self.gait != Gait::Swim && self.airborne < COYOTE_TIME {
                self.jump_due = 0.0;
                // Speed carries upwards: the faster the run, the longer the flight.
                let might = self.charge.max(0.62 * self.surge);
                self.velocity.y = JUMP_SPEED + (MIGHTY_JUMP - JUMP_SPEED) * might;
                if might > 0.2 {
                    self.quake = self.quake.max(might);
                }
                self.charge = 0.0;
                self.gait = Gait::Air;
                self.airborne = COYOTE_TIME;
            }
        }
        self.jump_held = controls.jump;
        self.recovery -= dt;
        if self.dash > 0.0 {
            self.dash -= dt;
            self.velocity = self.thrust;
            if self.dash <= 0.0 {
                self.velocity = self.thrust * 0.16;
            }
        }

        let falling = self.velocity.y;
        self.position = self.position + self.velocity * dt;
        let standing = self.collide(terrain, colliders, was == Gait::Ground && self.velocity.y <= 0.0 && !self.flying);
        if standing && self.gait != Gait::Swim {
            if falling < -3.0 {
                self.impact = self.impact.max((-falling / 14.0).min(1.0));
                if falling < -13.0 {
                    self.quake = self.quake.max((-falling / 40.0).min(1.0));
                }
            }
            if !self.flying {
                self.gait = Gait::Ground;
                self.airborne = 0.0;
            } else if controls.climb < 0.0 && self.velocity.length() < 6.0 {
                // Pressing down against the ground while hovering lands.
                self.flying = false;
                self.gait = Gait::Ground;
                self.airborne = 0.0;
            }
        } else {
            self.airborne += dt;
            if self.gait == Gait::Ground && self.airborne > COYOTE_TIME {
                self.gait = Gait::Air;
            }
        }
        self.impact *= 1.0 - approach(7.0);

        // Face the way we are going.
        let before = self.heading;
        if self.speed() > 0.4 && self.dash <= 0.0 {
            let toward = self.velocity.x.atan2(-self.velocity.z);
            let rate = if self.gait == Gait::Ground { 21.0 } else { 5.0 };
            self.heading += wrap(toward - self.heading) * approach(rate);
        }
        self.turning += (wrap(self.heading - before) / dt - self.turning) * approach(6.0);
        self.heading = self.heading.rem_euclid(std::f32::consts::TAU);
    }

    /// Resolves penetration; returns whether something walkable is underfoot.
    fn collide(&mut self, terrain: &Terrain, colliders: &Colliders, stick: bool) -> bool {
        let mut standing = false;
        for _ in 0..4 {
            let mut touched = false;
            for height in [RADIUS, HEIGHT * 0.5, HEIGHT - RADIUS] {
                let Some(contact) = colliders.touch(self.position + UP * height, RADIUS) else { continue };
                touched = true;
                let mut normal = contact.normal;
                let mut depth = contact.depth;
                if height == RADIUS && normal.y > STEEPEST {
                    // Stand on it rather than slide off it.
                    standing = true;
                    self.ground = normal;
                    (normal, depth) = (UP, depth / normal.y);
                }
                self.position = self.position + normal * depth;
                self.velocity = self.velocity - normal * self.velocity.dot(normal).min(0.0);
            }
            if !touched {
                break;
            }
        }
        let limit = terrain.size * 0.5 - 4.0;
        self.position.x = self.position.x.clamp(-limit, limit);
        self.position.z = self.position.z.clamp(-limit, limit);

        self.duck(terrain);
        // The broad slope decides footing; pebbles do not.
        let (height, normal) = terrain.footing(self.position);
        let gap = self.position.y - height;
        let walkable = normal.y > STEEPEST;
        // Feet follow the ground down small steps instead of launching off them.
        if gap <= 0.0 || (stick && walkable && !standing && gap < 0.3) {
            self.position.y = height;
            if walkable {
                standing = true;
                self.ground = normal;
                self.velocity.y = self.velocity.y.max(0.0);
            } else {
                self.velocity = self.velocity - normal * self.velocity.dot(normal).min(0.0);
            }
        }
        standing
    }
}

/// Smallest signed angle equivalent to `angle`.
fn wrap(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Third-person camera on a spring arm that shortens when something is in the way.
#[derive(Clone, Debug)]
pub struct Follow {
    pub yaw: f32,
    pub pitch: f32,
    /// Wanted arm length; below [`Self::FIRST_PERSON`] the camera is the eyes.
    pub zoom: f32,
    /// How far below standing eye level to look; for sitting down.
    pub stoop: f32,
    /// Extra arm length on top of the zoom; for going to sea.
    pub haul: f32,
    arm: f32,
    focus: Vec3,
    fov: f32,
    base_fov: f32,
}

impl Follow {
    pub const FIRST_PERSON: f32 = 0.9;

    pub fn new(player: &Player, yaw: f32, fov: f32) -> Self {
        Self { yaw, pitch: -0.12, zoom: 4.2, stoop: 0.0, haul: 0.0, arm: 4.2, focus: player.position + UP * EYES, fov, base_fov: fov }
    }

    pub fn first_person(&self) -> bool {
        self.zoom < Self::FIRST_PERSON
    }

    pub fn turn(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + pitch).clamp(-1.35, 1.35);
    }

    pub fn update(&mut self, dt: f32, player: &Player, terrain: &Terrain, colliders: &Colliders) -> Camera {
        let ease = |rate: f32| 1.0 - (-rate * dt).exp();
        let speed = player.velocity.length();
        let rush = smoothstep(7.0, 45.0, speed);
        self.fov += (self.base_fov * (1.0 + 0.24 * rush) - self.fov) * ease(4.0);
        let head = player.position + UP * (EYES - self.stoop);
        // Height lags a little, which swallows steps and pebbles.
        self.focus = Vec3::new(head.x, self.focus.y + (head.y - self.focus.y) * ease(16.0 + speed), head.z);
        let mut camera = Camera { position: self.focus, yaw: self.yaw, pitch: self.pitch, fov: self.fov };
        if self.first_person() {
            let (_, _, forward) = camera.basis();
            camera.position = head + Vec3::new(forward.x, 0.0, forward.z) * 0.12;
            return camera;
        }
        let (right, _, forward) = camera.basis();
        let shoulder = self.focus + right * (0.32 * (1.0 - player.stoop / LOWEST) * (self.zoom / 4.2).min(1.0));
        let reach = (self.zoom + self.haul) * (1.0 + 0.5 * rush);
        let free = colliders.sweep(terrain, shoulder, -forward, 0.2, reach);
        // Snap in so walls never cut through the view; ease back out.
        self.arm = if free < self.arm { free } else { self.arm + (free - self.arm) * ease(3.5) };
        camera.position = shoulder - forward * self.arm;
        let (ground, _) = terrain.footing(camera.position);
        camera.position.y = camera.position.y.max(ground.max(player.sea) + 0.22);
        camera
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::collide::{Limb, Shape};
    use crate::world::scatter::Instance;

    fn north() -> Camera {
        Camera { position: Vec3::ZERO, yaw: 0.0, pitch: 0.0, fov: 1.0 }
    }

    fn settle(player: &mut Player, seconds: f32, controls: Controls, terrain: &Terrain, colliders: &Colliders) {
        for _ in 0..(seconds * 60.0) as usize {
            player.update(1.0 / 60.0, &controls, &north(), terrain, colliders);
        }
    }

    fn walk() -> Controls {
        Controls { forward: 1.0, ..Controls::default() }
    }

    #[test]
    fn runs_forward_at_running_speed_and_stops() {
        let (terrain, colliders) = (Terrain::flat(64, 256.0, 5.0), Colliders::default());
        let mut player = Player::new(Vec3::new(0.0, 5.0, 0.0), 1.0);
        settle(&mut player, 2.0, walk(), &terrain, &colliders);
        assert!((player.speed() - RUN_SPEED).abs() < 0.3, "{}", player.speed());
        assert!(player.position.z < -9.0 && player.position.x.abs() < 1.0e-3);
        assert_eq!(player.gait, Gait::Ground);
        settle(&mut player, 1.0, Controls::default(), &terrain, &colliders);
        assert!(player.speed() < 0.05);
    }

    #[test]
    fn jumps_once_per_press_and_lands_where_it_should() {
        let (terrain, colliders) = (Terrain::flat(64, 256.0, 5.0), Colliders::default());
        let mut player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        settle(&mut player, 0.2, Controls::default(), &terrain, &colliders);
        let floor = player.position.y;
        settle(&mut player, 0.3, Controls { jump: true, ..Controls::default() }, &terrain, &colliders);
        assert!(player.position.y > floor + 0.9, "{}", player.position.y - floor);
        settle(&mut player, 3.0, Controls { jump: true, ..Controls::default() }, &terrain, &colliders);
        assert_eq!(player.gait, Gait::Ground);
        assert!((player.position.y - floor).abs() < 0.02);
    }

    #[test]
    fn trunks_stop_a_sprint_at_any_frame_rate() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let mut colliders = Colliders::default();
        let limb = Limb { radii: (0.35, 0.3), ..Limb::post(Vec3::ZERO, Vec3::new(0.0, 9.0, 0.0), 0.35) };
        colliders.set_shape(0, Shape::Limbs(vec![limb]));
        colliders.place(&[Instance::new(Vec3::new(0.0, 5.0, -8.0), 0.0, 1.0, 0, 0)], 256.0);
        for rate in [10.0, 30.0, 144.0] {
            let mut player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
            for _ in 0..(4.0 * rate) as usize {
                player.update(1.0 / rate, &Controls { sprint: true, ..walk() }, &north(), &terrain, &colliders);
                let d = player.position - Vec3::new(0.0, 5.0, -8.0);
                let gap = (d.x * d.x + d.z * d.z).sqrt();
                assert!(gap > 0.33 + RADIUS - 0.05, "{rate} fps: {gap}");
            }
        }
    }

    #[test]
    fn stands_on_a_thick_branch() {
        let terrain = Terrain::flat(64, 256.0, 5.0);
        let mut colliders = Colliders::default();
        let limb = Limb::post(Vec3::new(-4.0, 3.0, 0.0), Vec3::new(4.0, 3.0, 0.0), 0.25);
        colliders.set_shape(0, Shape::Limbs(vec![limb]));
        colliders.place(&[Instance::new(Vec3::new(0.0, 5.0, 0.0), 0.0, 1.0, 0, 0)], 256.0);
        let mut player = Player::new(Vec3::new(0.0, 11.0, 0.0), 0.0);
        settle(&mut player, 3.0, Controls::default(), &terrain, &colliders);
        assert_eq!(player.gait, Gait::Ground);
        assert!((player.position.y - 8.25).abs() < 0.05, "{}", player.position.y);
    }

    #[test]
    fn floats_in_the_sea_and_flies_out_of_it() {
        let (terrain, colliders) = (Terrain::flat(64, 256.0, -20.0), Colliders::default());
        let mut player = Player::new(Vec3::new(0.0, 6.0, 0.0), 0.0);
        settle(&mut player, 6.0, walk(), &terrain, &colliders);
        assert_eq!(player.gait, Gait::Swim);
        assert!((player.position.y + DRAUGHT).abs() < 0.1, "{}", player.position.y);
        assert!((player.speed() - SWIM_SPEED).abs() < 0.2);
        player.toggle_flight();
        settle(&mut player, 2.0, Controls { climb: 1.0, ..Controls::default() }, &terrain, &colliders);
        assert_eq!(player.gait, Gait::Fly);
        assert!(player.position.y > 10.0);
    }

    #[test]
    fn a_swimmer_rises_and_falls_with_the_tide() {
        let (terrain, colliders) = (Terrain::flat(64, 256.0, -20.0), Colliders::default());
        let mut player = Player::new(Vec3::new(0.0, 0.0, 0.0), 0.0);
        for sea in [0.45, -0.45] {
            player.sea = sea;
            settle(&mut player, 6.0, Controls::default(), &terrain, &colliders);
            assert_eq!(player.gait, Gait::Swim);
            assert!((player.position.y + DRAUGHT - sea).abs() < 0.1, "{}", player.position.y);
        }
    }

    #[test]
    fn holding_jump_turns_a_fall_into_a_glide() {
        let (terrain, colliders) = (Terrain::flat(64, 1024.0, 0.5), Colliders::default());
        let mut player = Player::new(Vec3::new(0.0, 60.0, 0.0), 0.0);
        settle(&mut player, 3.0, Controls { jump: true, ..walk() }, &terrain, &colliders);
        assert_eq!(player.gait, Gait::Glide);
        assert!(player.velocity.y > -3.2, "{}", player.velocity.y);
        assert!(player.speed() > 9.0);
    }

    #[test]
    fn the_follow_camera_stays_out_of_the_ground() {
        let (terrain, colliders) = (Terrain::flat(64, 256.0, 5.0), Colliders::default());
        let player = Player::new(Vec3::new(0.0, 5.0, 0.0), 0.0);
        let mut follow = Follow::new(&player, 0.0, 1.0);
        follow.pitch = 1.2;
        for _ in 0..60 {
            let camera = follow.update(1.0 / 60.0, &player, &terrain, &colliders);
            assert!(camera.position.y > 5.1);
        }
    }
}
