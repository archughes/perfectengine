//! Holes that a flight tears through the clouds, and how thick clouds are.
//!
//! While the character is inside a cloud, her path is kept as a short trail of
//! points that drift along with it. Around every stretch of the trail the
//! shaders push the cloud's puffs aside (`shaders/holes.wesl`). Each point
//! opens, stays open for a while and closes again.

use std::collections::VecDeque;

use crate::geometry::implicit::Vec3;
use super::asset::SourceSurfel;
use super::camera::Camera;
use super::clouds::{self, Shapes};
use super::noise::smoothstep;
use super::renderer::Environment;
use super::scatter::{unrotate, Instance};
use super::terrain::Terrain;

/// Points of the trail; matches HOLE_POINTS in common.wesl.
pub const MAX_POINTS: usize = 24;
/// From this many points on, the oldest hurry to close, so that their places
/// are free before they are needed.
const CROWDED: usize = 13;
/// No cloud reaches below this.
const LOWEST: f32 = 560.0;
/// Vapour this far outside a cloud still counts as part of it.
const FRINGE: f32 = 8.0;
/// How many radii away a hole still moves the puffs; as in holes.wesl.
const REACH: f32 = 4.0;

/// Signed distance to a cloud's surface, on a coarse grid in its own space.
#[derive(Clone, Debug, Default)]
pub struct Body {
    low: Vec3,
    cell: f32,
    size: [usize; 3],
    distance: Vec<f32>,
}

impl Body {
    pub fn sample(low: Vec3, high: Vec3, cell: f32, distance: impl Fn(Vec3) -> f32) -> Self {
        let count = |low: f32, high: f32| ((high - low) / cell).ceil().max(1.0) as usize + 1;
        let size = [count(low.x, high.x), count(low.y, high.y), count(low.z, high.z)];
        let mut grid = Vec::with_capacity(size[0] * size[1] * size[2]);
        for y in 0..size[1] {
            for z in 0..size[2] {
                grid.extend((0..size[0]).map(|x| distance(low + Vec3::new(x as f32, y as f32, z as f32) * cell)));
            }
        }
        Self { low, cell, size, distance: grid }
    }

    /// For thin sheets: near one of the puffs is inside.
    pub fn around(puffs: &[SourceSurfel], cell: f32) -> Self {
        let fold = |start: f32, pick: fn(f32, f32) -> f32| {
            puffs.iter().fold(Vec3::new(start, start, start), |sum, puff| {
                let p = puff.position;
                Vec3::new(pick(sum.x, p.x), pick(sum.y, p.y), pick(sum.z, p.z))
            })
        };
        let margin = Vec3::new(cell, cell, cell);
        let (low, high) = (fold(f32::MAX, f32::min) - margin, fold(f32::MIN, f32::max) + margin);
        let mut near = Self::sample(low, high, cell, |_| cell);
        for puff in puffs {
            let thick = puff.radius * puff.aspect;
            let at = (puff.position - low) * cell.recip();
            for corner in 0..8 {
                let node = [at.x as usize + (corner & 1), at.y as usize + (corner >> 1 & 1), at.z as usize + (corner >> 2)];
                let offset = low + Vec3::new(node[0] as f32, node[1] as f32, node[2] as f32) * cell - puff.position;
                let index = near.index(node);
                near.distance[index] = near.distance[index].min(offset.length() - thick - cell * 0.5);
            }
        }
        near
    }

    fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        let clamp = |v: usize, axis: usize| v.min(self.size[axis] - 1);
        (clamp(y, 1) * self.size[2] + clamp(z, 2)) * self.size[0] + clamp(x, 0)
    }

    /// Negative inside. Far from the cloud it is only a rough guess.
    pub fn distance(&self, p: Vec3) -> f32 {
        if self.distance.is_empty() {
            return f32::MAX;
        }
        let q = (p - self.low) * self.cell.recip();
        let inside = |v: f32, axis: usize| v.clamp(0.0, (self.size[axis] - 1) as f32);
        let near = Vec3::new(inside(q.x, 0), inside(q.y, 1), inside(q.z, 2));
        let (x, y, z) = (near.x as usize, near.y as usize, near.z as usize);
        let f = Vec3::new(near.x.fract(), near.y.fract(), near.z.fract());
        let along = |y: usize, z: usize| {
            let (a, b) = (self.distance[self.index([x, y, z])], self.distance[self.index([x + 1, y, z])]);
            a + (b - a) * f.x
        };
        let across = |y: usize| along(y, z) + (along(y, z + 1) - along(y, z)) * f.z;
        across(y) + (across(y + 1) - across(y)) * f.y + (q - near).length() * self.cell
    }
}

/// Signed distance from a point to the surface of a placed cloud, in metres.
fn distance_to(body: &Body, cloud: &Instance, p: Vec3) -> f32 {
    let [x, y, z] = cloud.position;
    body.distance(unrotate(cloud.rotation, p - Vec3::new(x, y, z)) * cloud.scale.recip()) * cloud.scale
}

/// The cloud that a point is deepest in, or nearest to.
fn deepest<'a>(shapes: &Shapes, sky: &'a [Instance], p: Vec3) -> Option<(&'a Instance, f32)> {
    sky.iter()
        .filter_map(|cloud| Some((cloud, distance_to(shapes.body(cloud.root)?, cloud, p))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// How thick the vapour is around the camera, in [0, 1].
pub fn vapour(shapes: &Shapes, sky: &[Instance], eye: Vec3) -> f32 {
    if eye.y < LOWEST {
        return 0.0;
    }
    deepest(shapes, sky, eye).map_or(0.0, |(cloud, distance)| {
        let formed = (cloud.flags >> Instance::SHAKE_SHIFT) as f32 / 255.0;
        // Ripples and ice are only a veil.
        let thick = if cloud.seed >> 16 == 0 { 1.0 } else { 0.25 };
        smoothstep(4.0, -36.0, distance) * formed * thick
    })
}

/// Adds the insides of the clouds that hold the camera or have a hole in them.
/// Nothing of them could be seen from anywhere else.
pub fn fill(shapes: &Shapes, sky: &mut Vec<Instance>, eye: Vec3, holes: &[Hole]) {
    if holes.is_empty() && eye.y < LOWEST {
        return;
    }
    let mut fillings = Vec::new();
    for cloud in sky.iter() {
        let (Some(filling), Some(body)) = (shapes.filling(cloud.root), shapes.body(cloud.root)) else { continue };
        let near = |p: Vec3, reach: f32| distance_to(body, cloud, p) < reach;
        if near(eye, 25.0) || holes.iter().any(|hole| near(hole.at, hole.radius + 25.0)) {
            // Seeds stay unique and in order.
            fillings.push(Instance { root: filling, seed: cloud.seed | Instance::FILLING_SEED, ..*cloud });
        }
    }
    fillings.truncate(clouds::MAX_FILLINGS);
    sky.append(&mut fillings);
}

/// Where the trail breaks through the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouth {
    /// On the way through.
    No,
    /// With the cloud's outward direction there.
    Entry(Vec3),
    Exit(Vec3),
}

/// One point of the trail, as the renderer needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    pub at: Vec3,
    pub radius: f32,
    /// The radius one frame ago.
    pub before: f32,
    pub age: f32,
    /// Whether the way from the point before leads here.
    pub joined: bool,
    pub mouth: Mouth,
    /// Tells points apart for as long as they live.
    pub seed: u32,
}

impl Hole {
    /// Three vectors; the layout is described in common.wesl.
    pub fn pack(&self) -> [[f32; 4]; 3] {
        let (kind, normal) = match self.mouth {
            Mouth::No => (0.0, Vec3::ZERO),
            Mouth::Entry(normal) => (1.0, normal),
            Mouth::Exit(normal) => (2.0, normal),
        };
        [
            [self.at.x, self.at.y, self.at.z, self.radius],
            [self.before, self.age, if self.joined { 1.0 } else { 0.0 }, kind],
            [normal.x, normal.y, normal.z, self.seed as f32],
        ]
    }
}

/// A sphere around everything that the trail moves; w is its radius.
pub fn bound(trail: &[Hole]) -> [f32; 4] {
    let (Some(first), Some(last)) = (trail.first(), trail.last()) else { return [0.0; 4] };
    let middle = first.at.lerp(last.at, 0.5);
    let reach = trail.iter().map(|hole| (hole.at - middle).length() + hole.radius * REACH).fold(0.0, f32::max);
    [middle.x, middle.y, middle.z, reach]
}

#[derive(Clone, Copy, Debug)]
struct Point {
    at: Vec3,
    /// Metres per second of the layer it drifts with.
    drift: Vec3,
    /// Radius when fully open.
    reach: f32,
    age: f32,
    before: f32,
    joined: bool,
    mouth: Mouth,
    seed: u32,
}

impl Point {
    /// Seconds until nothing is left of it. Wide holes last longer.
    fn life(&self) -> f32 {
        21.0 + 0.45 * self.reach
    }

    /// Bursts open, faster when wide, and closes slowly.
    fn radius(&self) -> f32 {
        let open = 0.32 + 0.68 * (1.0 - (-self.age * (0.8 + 0.05 * self.reach)).exp());
        self.reach * open * (1.0 - smoothstep(0.5, 1.0, self.age / self.life()))
    }
}

/// The trail. It is empty unless somebody has been in a cloud lately.
#[derive(Clone, Debug, Default)]
pub struct Holes {
    trail: VecDeque<Point>,
    time: Option<f32>,
    inside: bool,
    made: u32,
}

/// How wide a hole somebody makes at this speed.
fn reach(speed: f32, dashing: bool) -> f32 {
    if dashing {
        return 40.0;
    }
    2.0 + 4.0 * smoothstep(1.0, 9.0, speed) + 30.0 * smoothstep(12.0, 46.0, speed)
}

impl Holes {
    /// Follows somebody at `p` through the sky of this moment.
    pub fn update(&mut self, shapes: &Shapes, environment: &Environment, p: Vec3, velocity: Vec3, dashing: bool) {
        let dt = environment.time - self.time.replace(environment.time).unwrap_or(environment.time);
        if dt < 0.0 {
            // Another day.
            self.trail.clear();
            self.inside = false;
        } else {
            self.age(dt);
        }
        if p.y < LOWEST && !self.inside {
            return;
        }
        let sky = clouds::drifting(shapes, environment, p);
        let within = deepest(shapes, &sky, p).filter(|(cloud, distance)| {
            // Too young a cloud has nothing to part.
            *distance < FRINGE && cloud.flags >> Instance::SHAKE_SHIFT > 60
        });
        let Some((cloud, _)) = within else {
            if std::mem::take(&mut self.inside) {
                let outward = velocity.normalized_or(Vec3::new(0.0, 1.0, 0.0));
                let normal = self.surface(shapes, &sky, p).unwrap_or(outward);
                if let Some(tip) = self.trail.back_mut() {
                    tip.mouth = Mouth::Exit(normal);
                }
            }
            return;
        };
        let reach = reach(velocity.length(), dashing);
        let drift = clouds::drift(cloud.seed, environment);
        let tip = Point { at: p, drift, reach, age: 0.0, before: 0.0, joined: true, mouth: Mouth::No, seed: 0 };
        if !std::mem::replace(&mut self.inside, true) {
            let normal = self.surface(shapes, &sky, p).unwrap_or(-velocity.normalized_or(Vec3::new(0.0, 1.0, 0.0)));
            self.push(Point { joined: false, mouth: Mouth::Entry(normal), ..tip });
            self.push(tip);
            return;
        }
        // The last point travels with her until the one before is far behind;
        // sooner if she turns.
        let count = self.trail.len();
        let far = count >= 2 && {
            let way = p - self.trail[count - 2].at;
            let ahead = velocity - drift;
            let straight = way.dot(ahead) > 0.96 * way.length() * ahead.length();
            way.length() > if straight { 34.0 } else { (reach * 0.8).clamp(8.0, 28.0) }
        };
        if let Some(last) = self.trail.back_mut() {
            // A dash is over in an instant, but its hole is not.
            let widest = last.reach.max(reach);
            let tip = Point { reach: widest, seed: last.seed, ..tip };
            *last = Point { before: tip.radius(), ..tip };
        }
        if far {
            self.push(tip);
        }
    }

    fn age(&mut self, dt: f32) {
        let count = self.trail.len();
        for (index, point) in self.trail.iter_mut().enumerate() {
            point.before = point.radius();
            point.at = point.at + point.drift * dt;
            let crowd = (count - 1 - index).saturating_sub(CROWDED) as f32;
            point.age += dt * (1.0 + 1.3 * crowd);
        }
        while self.trail.front().is_some_and(|point| point.age >= point.life()) {
            self.trail.pop_front();
        }
    }

    fn push(&mut self, point: Point) {
        if self.trail.len() == MAX_POINTS {
            self.trail.pop_front();
        }
        self.made = (self.made + 1) % 4096;
        self.trail.push_back(Point { before: point.radius(), seed: self.made, ..point });
    }

    /// Which way is out of the nearest cloud.
    fn surface(&self, shapes: &Shapes, sky: &[Instance], p: Vec3) -> Option<Vec3> {
        let (cloud, _) = deepest(shapes, sky, p)?;
        let body = shapes.body(cloud.root)?;
        const STEP: f32 = 15.0;
        let slope = |axis: Vec3| distance_to(body, cloud, p + axis * STEP) - distance_to(body, cloud, p - axis * STEP);
        let out = Vec3::new(slope(Vec3::new(1.0, 0.0, 0.0)), slope(Vec3::new(0.0, 1.0, 0.0)), slope(Vec3::new(0.0, 0.0, 1.0)));
        out.normalized()
    }

    pub fn list(&self) -> Vec<Hole> {
        self.trail
            .iter()
            .map(|point| Hole {
                at: point.at, radius: point.radius(), before: point.before, age: point.age,
                joined: point.joined, mouth: point.mouth, seed: point.seed,
            })
            .collect()
    }
}

/// The script of a film: straight up through a cloud, then a look at the hole
/// from outside, from above and from the ground while it closes.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    /// Where she goes in and comes out, before the wind moves them.
    entry: Vec3,
    exit: Vec3,
    /// Direction of the flight.
    axis: Vec3,
    drift: Vec3,
    /// From the way out to where it can be watched.
    aside: Vec3,
}

/// Metres flown before the cloud.
const RUN_UP: f32 = 190.0;
/// Seconds between coming out and the next cuts.
const CUTS: [f32; 4] = [2.6, 7.0, 13.0, 38.0];

impl Flight {
    /// Picks a well-grown heap above the middle of the island.
    pub fn plan(shapes: &Shapes, environment: &Environment) -> Option<Self> {
        let sky = clouds::drifting(shapes, environment, Vec3::ZERO);
        let place = |cloud: &Instance| Vec3::new(cloud.position[0], cloud.position[1], cloud.position[2]);
        let cloud = sky
            .iter()
            .filter(|cloud| cloud.seed >> 16 == 0 && cloud.scale > 0.75 && cloud.flags >> Instance::SHAKE_SHIFT == 255)
            .min_by(|a, b| {
                let away = |cloud: &Instance| cloud.position[0].hypot(cloud.position[2]);
                away(a).total_cmp(&away(b))
            })?;
        let body = shapes.body(cloud.root)?;
        // Along the light, if it is high enough: then it shines through.
        let sun = environment.sun_direction();
        let up = Vec3::new(0.0, 1.0, 0.0);
        let axis = if sun.y > 0.6 { sun } else { (sun * 0.4 + up).normalized_or(up) };
        let middle = place(cloud) + up * (60.0 * cloud.scale);
        let inside = |along: f32| distance_to(body, cloud, middle + axis * along) < 0.0;
        let edge = |way: f32| (0..100).map(|step| step as f32 * 8.0).take_while(|along| inside(along * way)).last().map(|along| middle + axis * (along * way));
        let exit = edge(1.0)?;
        // The most open place that sees some way down the hole, but not from
        // right behind the light, which would flatten everything.
        let room = |arm: Vec3| {
            let clear = |share: f32| deepest(shapes, &sky, exit + arm * share).map_or(f32::MAX, |(_, distance)| distance / share);
            (2..=8).map(|step| clear(step as f32 / 8.0)).fold(f32::MAX, f32::min)
        };
        let aside = (0..4)
            .flat_map(|step| (0..16).map(move |turn| (0.25 + 0.25 * step as f32, turn as f32 * std::f32::consts::TAU / 16.0)))
            .map(|(rise, turn)| Vec3::new(rise.cos() * turn.cos(), rise.sin(), rise.cos() * turn.sin()) * 160.0)
            .filter(|arm| (0.45..0.8).contains(&(arm.dot(axis) / 160.0)))
            .max_by(|a, b| room(*a).total_cmp(&room(*b)))
            .unwrap_or(up * 150.0);
        Some(Self { entry: edge(-1.0)?, exit, axis, drift: clouds::drift(cloud.seed, environment), aside })
    }

    pub fn start(&self) -> Vec3 {
        self.entry - self.axis * RUN_UP
    }

    /// When she comes out, more or less.
    fn out(&self) -> f32 {
        (RUN_UP + (self.exit - self.entry).length()) / 47.0 + 1.0
    }

    pub fn length(&self) -> f32 {
        self.out() + CUTS[3]
    }

    /// Yaw and pitch towards a point far beyond the cloud.
    pub fn heading(&self, p: Vec3, t: f32) -> (f32, f32) {
        let to = self.exit + self.drift * t + self.axis * 500.0 - p;
        (to.x.atan2(-to.z), to.y.atan2(to.x.hypot(to.z)))
    }

    pub fn under_way(&self, p: Vec3, t: f32) -> bool {
        (p - self.exit - self.drift * t).dot(self.axis) < 60.0
    }

    pub fn camera(&self, p: Vec3, t: f32, own: Camera, terrain: &Terrain) -> Camera {
        let (entry, exit) = (self.entry + self.drift * t, self.exit + self.drift * t);
        let since = t - self.out();
        if (p - exit).dot(self.axis) < -40.0 && since < 0.0 {
            own
        } else if since < CUTS[0] {
            Camera::looking_at(exit + self.aside, exit - self.axis * 15.0, 55.0)
        } else if (CUTS[1]..CUTS[2]).contains(&since) {
            // Down the line of the hole, to the ground or as far as there is air.
            let mut eye = entry - self.axis * ((entry.y - 20.0) / self.axis.y.max(0.2));
            eye.y = terrain.height(eye.x, eye.z).max(1.0) + 1.7;
            Camera::looking_at(eye, entry, 34.0)
        } else {
            Camera::looking_at(exit + self.aside + Vec3::new(0.0, 60.0, 0.0), exit - self.axis * 15.0, 45.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ball of vapour, ninety metres across at its natural size.
    fn shapes() -> Shapes {
        let ball = |p: Vec3| p.length() - 90.0;
        let body = Body::sample(Vec3::new(-150.0, -150.0, -150.0), Vec3::new(150.0, 150.0, 150.0), 20.0, ball);
        Shapes { roots: [vec![7], Vec::new(), Vec::new()], insides: vec![(7, Some(8), body)] }
    }

    fn weather(time: f32) -> Environment {
        Environment { cloudiness: 0.6, time, ..Environment::default() }
    }

    const STEP: f32 = 1.0 / 60.0;

    /// Where the biggest cloud near the origin is at some moment.
    fn target(shapes: &Shapes, time: f32) -> (Vec3, f32) {
        let sky = clouds::drifting(shapes, &weather(time), Vec3::ZERO);
        let cloud = sky.iter().filter(|cloud| cloud.position[0].hypot(cloud.position[2]) < 3000.0).max_by(|a, b| a.scale.total_cmp(&b.scale)).unwrap();
        (Vec3::new(cloud.position[0], cloud.position[1], cloud.position[2]), cloud.scale)
    }

    /// Flies straight up through the cloud. Returns the trail, the time, and
    /// when she left the cloud.
    fn pierce(shapes: &Shapes, speed: f32) -> (Holes, f32, f32) {
        let mut holes = Holes::default();
        let (middle, scale) = target(shapes, 10.0);
        let velocity = Vec3::new(0.0, speed, 0.0);
        let mut p = middle - velocity * (180.0 * scale / speed);
        let mut time = 10.0;
        let mut left = time;
        while p.y < middle.y + 180.0 * scale {
            let drift = clouds::drift(0, &weather(0.0));
            holes.update(shapes, &weather(time), p, velocity + drift, false);
            if holes.inside {
                left = time;
            }
            assert!(holes.trail.len() <= MAX_POINTS);
            let inside = (p - middle - clouds::drift(0, &weather(0.0)) * (time - 10.0)).length() < 90.0 * scale - 30.0;
            assert!(!inside || !holes.trail.is_empty(), "nothing recorded inside");
            assert!((p.y - middle.y).abs() < 90.0 * scale + 30.0 || p.y > middle.y || holes.trail.is_empty(), "recorded before the cloud");
            // Upwards as the cloud sees it.
            p = p + (velocity + clouds::drift(0, &weather(0.0))) * STEP;
            time += STEP;
        }
        (holes, time, left)
    }

    #[test]
    fn only_a_flight_through_a_cloud_leaves_a_hole() {
        let shapes = shapes();
        let (holes, _, _) = pierce(&shapes, 45.0);
        let list = holes.list();
        assert!(matches!(list.first().unwrap().mouth, Mouth::Entry(normal) if normal.y < -0.5));
        assert!(matches!(list.last().unwrap().mouth, Mouth::Exit(normal) if normal.y > 0.5));
        assert!(!list[0].joined && list[1..].iter().all(|hole| hole.joined));
        assert!(!holes.inside);
        // Down in the trees, and between the clouds, nothing happens.
        let mut idle = Holes::default();
        for step in 0..600 {
            let p = Vec3::new(step as f32, if step < 300 { 30.0 } else { 610.0 }, 0.0);
            idle.update(&shapes, &weather(10.0 + step as f32 * STEP), p, Vec3::new(60.0, 0.0, 0.0), true);
        }
        assert!(idle.list().is_empty());
        // Neither does a clear sky.
        let clear = Environment { cloudiness: 0.0, time: 10.0, ..Environment::default() };
        idle.update(&shapes, &clear, target(&shapes, 10.0).0, Vec3::ZERO, true);
        assert!(idle.list().is_empty());
    }

    #[test]
    fn speed_makes_wide_holes_and_all_of_them_close_softly() {
        let shapes = shapes();
        let mut widest = Vec::new();
        for speed in [11.0, 47.0] {
            let (mut holes, mut time, left) = pierce(&shapes, speed);
            let mut peak: f32 = 0.0;
            let mut last = f32::MAX;
            while !holes.trail.is_empty() {
                let now = holes.trail.iter().map(Point::radius).fold(0.0, f32::max);
                assert!(last - now < 0.1 || last == f32::MAX, "closed with a jump");
                (peak, last) = (peak.max(now), now);
                time += STEP;
                holes.update(&shapes, &weather(time), Vec3::ZERO, Vec3::ZERO, false);
                assert!(time - left < 45.0, "never closed");
            }
            assert!(time - left > 20.0, "gone after {} s", time - left);
            widest.push(peak);
        }
        assert!((4.0..9.0).contains(&widest[0]) && (25.0..41.0).contains(&widest[1]), "{widest:?}");
    }

    #[test]
    fn the_trail_never_overflows_and_forgets_only_what_has_closed() {
        let shapes = shapes();
        let mut holes = Holes::default();
        let (middle, scale) = target(&shapes, 10.0);
        let mut lost: f32 = 0.0;
        for step in 0..6000 {
            let time = 10.0 + step as f32 * STEP;
            let turn = step as f32 * STEP * 1.1;
            // Round and round inside, moving along with the cloud.
            let drift = clouds::drift(0, &weather(0.0)) * (time - 10.0);
            let p = middle + drift + Vec3::new(turn.cos(), 0.3 * (turn * 0.37).sin(), turn.sin()) * (40.0 * scale);
            let oldest = holes.trail.front().map(|point| (point.seed, point.radius()));
            holes.update(&shapes, &weather(time), p, Vec3::new(-turn.sin(), 0.0, turn.cos()) * 47.0, step % 200 < 10);
            if let Some((seed, radius)) = oldest {
                if holes.trail.front().is_none_or(|point| point.seed != seed) {
                    lost = lost.max(radius);
                }
            }
            assert!(holes.trail.len() <= MAX_POINTS);
            assert!(holes.trail.iter().all(|point| point.at.length().is_finite()));
        }
        assert!(holes.made > 100, "{}", holes.made);
        assert!(lost < 2.0, "a hole {lost} m wide vanished");
        assert!(bound(&holes.list())[3].is_finite());
    }

    #[test]
    fn the_inside_of_a_cloud_is_drawn_only_when_it_can_be_seen() {
        let shapes = shapes();
        let sky = clouds::drifting(&shapes, &weather(10.0), Vec3::ZERO);
        let count = |eye: Vec3, holes: &[Hole]| {
            let mut sky = sky.clone();
            fill(&shapes, &mut sky, eye, holes);
            assert!(sky.windows(2).all(|pair| pair[0].seed < pair[1].seed));
            sky.iter().filter(|cloud| cloud.root == 8).count()
        };
        let (middle, _) = target(&shapes, 10.0);
        assert_eq!(count(Vec3::new(0.0, 2.0, 0.0), &[]), 0);
        assert!((1..=clouds::MAX_FILLINGS).contains(&count(middle, &[])));
        assert!(count(Vec3::new(0.0, 2.0, 0.0), &pierce(&shapes, 40.0).0.list()) >= 1);
        assert!(vapour(&shapes, &sky, middle) > 0.9 && vapour(&shapes, &sky, Vec3::new(0.0, 2.0, 0.0)) == 0.0);
    }
}
