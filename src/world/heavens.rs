//! What hangs in the sky: a catalogue of stars, the planets and the moon on one
//! arc with the sun, a meteor now and then, and the light all of it sends down.
//!
//! Everything but the sun is an ordinary surfel asset on a dome that travels
//! with the camera, so clouds, trees and hills hide it like anything else. Where
//! each body stands is worked out afresh for every frame from the calendar.

use std::f32::consts::{PI, TAU};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::hero::{compose, from_frame, quaternion};
use super::noise::{fbm3, hash3, smoothstep, Rng};
use super::renderer::Environment;
use super::scatter::Instance;

/// Metres to the stars: well beyond the farthest cloud.
pub const DOME: f32 = 40_000.0;
/// The most bodies one frame can hold.
pub const MAX_BODIES: usize = 3 + PLANETS.len();
/// The point the sky turns around: due north, and as high as the island lies.
const POLE: Vec3 = Vec3::new(0.0, 0.570_035, -0.821_620);
/// Days from new moon to new moon. Short, like the seasons, so that every night
/// has a moon of its own.
const MONTH: f32 = 12.0;
/// Age of the moon at the start of day 0: full on the first evening.
const FIRST_MOON: f32 = 0.42;
/// Days the planets take to go round once, for one as far out as this world.
const YEAR: f32 = 96.0;
const STARS: usize = 6400;
/// Apparent radius of the moon in radians, about four times as large as life:
/// any smaller and there would be no seas or craters to see.
const MOON_SIZE: f32 = 0.0175;
/// How steeply the arc of the planets crosses the sun's daily path.
const TILT: f32 = 0.34;

/// Tells the shader what kind of light it draws. Matches scene.wesl.
const STAR: u32 = 0;
const PLANET: u32 = 1;
const METEOR: u32 = 2;
const MOON: u32 = 3;

/// Root clusters of the bodies. Empty where a world has no sky.
#[derive(Clone, Debug, Default)]
pub struct Bodies(pub Vec<u32>);

/// A wandering light: how far out it circles, compared to this world, where it
/// starts, how bright it looks and what colour.
struct Planet {
    orbit: f32,
    start: f32,
    glow: f32,
    color: [f32; 3],
}

const PLANETS: [Planet; 5] = [
    Planet { orbit: 0.39, start: 5.4, glow: 0.62, color: [1.0, 0.86, 0.74] },
    Planet { orbit: 0.72, start: 5.79, glow: 1.0, color: [1.0, 0.98, 0.9] },
    Planet { orbit: 1.6, start: 0.69, glow: 0.74, color: [1.0, 0.56, 0.32] },
    Planet { orbit: 5.2, start: 5.42, glow: 0.88, color: [1.0, 0.9, 0.72] },
    Planet { orbit: 9.5, start: 4.48, glow: 0.7, color: [1.0, 0.84, 0.52] },
];

/// One fixed star.
#[derive(Clone, Copy, Debug)]
pub struct Star {
    pub direction: Vec3,
    /// Astronomers' magnitude: smaller is brighter, and 6 is hard to see.
    pub magnitude: f32,
    pub color: [f32; 3],
}

/// Figures of this sky: right ascension and declination of the middle, degrees,
/// then stars as offsets in degrees with their magnitudes.
type Figure = (f32, f32, &'static [(f32, f32, f32)]);

const FIGURES: [Figure; 8] = [
    // The Lantern, whose top ring is the pole star.
    (20.0, 81.0, &[(0.0, 9.0, 2.0), (-3.4, 4.6, 2.7), (3.4, 4.6, 2.8), (-4.2, -2.4, 2.4), (4.2, -2.4, 2.6), (-2.0, -6.4, 3.2), (2.0, -6.4, 3.1), (0.0, 0.6, 3.5)]),
    // The Blade: a long straight line, a guard across it, and a red pommel.
    (75.0, 18.0, &[(-15.0, 9.0, 2.2), (-10.2, 6.3, 2.6), (-5.4, 3.5, 2.3), (-0.8, 0.8, 2.5), (4.2, -2.4, 2.1), (2.6, 1.6, 3.0), (6.0, -6.0, 3.0), (9.6, -5.6, 1.0)]),
    // The Heron: a neck like a hook, a body, one long leg.
    (150.0, 30.0, &[(-9.0, 9.5, 2.5), (-5.5, 11.6, 2.9), (-2.6, 9.4, 2.7), (-2.8, 5.2, 3.0), (0.4, 1.8, 1.4), (5.6, 1.0, 2.6), (10.4, 3.4, 2.9), (1.2, -4.6, 3.0), (0.4, -10.8, 2.8)]),
    // The Kite and its tail.
    (205.0, 5.0, &[(0.0, 8.4, 1.6), (-5.6, 1.6, 2.4), (5.0, 1.8, 2.5), (0.0, -6.8, 2.2), (2.4, -10.8, 3.3), (0.6, -14.2, 3.2), (3.4, -17.6, 3.4)]),
    // The Sickle.
    (258.0, 44.0, &[(-7.0, 4.5, 2.4), (-4.4, 8.0, 2.6), (0.0, 9.4, 2.0), (4.6, 7.8, 2.7), (7.2, 3.8, 2.5), (7.6, -1.2, 2.9), (6.0, -7.4, 3.0), (4.8, -12.0, 1.8)]),
    // The Turtle: a dome of stars, a head, two feet.
    (300.0, -12.0, &[(-8.0, 0.0, 2.6), (-5.0, 4.6, 2.8), (0.0, 6.4, 2.3), (5.0, 4.6, 2.8), (8.0, 0.0, 2.6), (12.6, 1.6, 1.9), (-5.2, -3.8, 3.3), (5.0, -3.8, 3.3)]),
    // The Crown, small and neat.
    (340.0, 25.0, &[(-4.6, 2.6, 3.0), (-3.0, -0.6, 2.8), (-0.8, -2.4, 1.9), (1.8, -1.8, 2.7), (3.6, 0.6, 3.0), (4.4, 3.8, 3.2)]),
    // The Two Doors: a pair of upright pairs.
    (30.0, -8.0, &[(-7.0, 5.6, 1.7), (-6.2, -5.0, 2.3), (5.8, 5.0, 2.2), (6.8, -5.8, 0.6), (-0.4, 7.4, 3.2)]),
];

/// Where the band of the galaxy runs, as its pole among the fixed stars. Matches
/// heavens.wesl.
const GALAXY_POLE: Vec3 = Vec3::new(0.612, 0.52, -0.596);

/// Among the fixed stars +y is the pole and right ascension turns from +x to -z,
/// eastwards, the way they come up.
fn fixed(right_ascension: f32, declination: f32) -> Vec3 {
    let (a, d) = (right_ascension.to_radians(), declination.to_radians());
    Vec3::new(a.cos() * d.cos(), d.sin(), -a.sin() * d.cos())
}

/// A star's colour from how hot it is: 0 ember, 1 blue white.
fn star_color(heat: f32) -> [f32; 3] {
    const RAMP: [[f32; 3]; 5] = [[1.0, 0.55, 0.28], [1.0, 0.76, 0.5], [1.0, 0.94, 0.84], [0.86, 0.92, 1.0], [0.6, 0.75, 1.0]];
    let at = heat.clamp(0.0, 1.0) * 3.999;
    let (low, t) = (at as usize, at.fract());
    std::array::from_fn(|c| RAMP[low][c] + (RAMP[low + 1][c] - RAMP[low][c]) * t)
}

/// Every star. Three times as many for each magnitude fainter, as in any sky,
/// and the faint ones crowd towards the band of the galaxy.
pub fn catalogue(seed: u64) -> Vec<Star> {
    let mut rng = Rng::new(seed ^ 0x57A2);
    let mut stars = Vec::with_capacity(STARS);
    for (right_ascension, declination, figure) in FIGURES {
        let middle = fixed(right_ascension, declination);
        // East is to the left of north when looking up.
        let east = Vec3::new(0.0, 1.0, 0.0).cross(middle).normalized_or(Vec3::new(1.0, 0.0, 0.0));
        let north = middle.cross(east);
        for &(x, y, magnitude) in figure {
            let direction = (middle - east * x.to_radians().tan() + north * y.to_radians().tan()).normalized_or(middle);
            // The brightest of a figure tend to be either hot or old and red.
            let heat = if magnitude <= 1.0 { 0.12 } else { 0.45 + 0.5 * rng.unit() };
            stars.push(Star { direction, magnitude, color: star_color(heat) });
        }
    }
    while stars.len() < STARS {
        let magnitude = 6.4 + (1.0 - rng.unit()).log10() * 2.0;
        let mut direction = rng.direction();
        // Four in ten of the faint ones belong to the band.
        if magnitude > 3.6 && rng.unit() < 0.4 {
            let height = direction.dot(GALAXY_POLE);
            direction = (direction - GALAXY_POLE * (height * (1.0 - rng.unit() * 0.4))).normalized_or(direction);
        }
        // Nothing bright stands about in a figure and spoils it.
        let near = |figure: &Figure| fixed(figure.0, figure.1).dot(direction) > 0.975;
        if magnitude < 3.7 && FIGURES.iter().any(near) {
            continue;
        }
        let warm = rng.unit() < 0.3;
        let heat = if warm { 0.5 * rng.unit() } else { 0.45 + 0.55 * rng.unit() };
        stars.push(Star { direction, magnitude: magnitude.max(-0.9), color: star_color(heat) });
    }
    stars
}

/// A point of light; `glow` from 0 to 1 is how bright.
fn light(position: Vec3, glow: f32, color: [f32; 3]) -> SourceSurfel {
    // The shader decides how many pixels a light takes, whatever its size here.
    SourceSurfel { ao: glow, ..SourceSurfel::disc(position, -position.normalized_or(POLE), 1.0e-3, color, Material::Star) }
}

/// Brightness on the scale the shader expands again, from magnitude.
fn glow(magnitude: f32) -> f32 {
    ((6.9 - magnitude) / 7.8).clamp(0.0, 1.0)
}

/// One dark sea of the moon or one of its craters: a place on its face, -1 to 1
/// each way, and a radius.
const SEAS: [(f32, f32, f32); 11] = [
    (-0.52, 0.3, 0.3), (-0.62, -0.06, 0.24), (-0.22, 0.52, 0.27), (0.24, 0.4, 0.2), (0.42, 0.14, 0.2), (0.62, -0.02, 0.15),
    (0.5, -0.22, 0.12), (0.78, 0.26, 0.09), (-0.34, -0.34, 0.17), (-0.62, -0.38, 0.1), (0.02, 0.76, 0.1),
];

/// The near side of the moon: a cap of discs that face +z, tilted by craters.
fn moon(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed ^ 0x3003);
    let on_face = |x: f32, y: f32| Vec3::new(x, y, (1.0 - x * x - y * y).max(0.0).sqrt());
    let mut craters: Vec<(Vec3, f32, f32)> = [(-0.12, -0.7, 0.075), (-0.33, 0.14, 0.06), (-0.63, 0.12, 0.045), (0.1, -0.3, 0.09), (0.3, -0.52, 0.08)]
        .iter()
        .enumerate()
        .map(|(index, &(x, y, radius))| (on_face(x, y), radius, if index < 3 { 1.0 } else { 0.0 }))
        .collect();
    for _ in 0..150 {
        let out = rng.direction();
        let radius = 0.02 / (0.16 + rng.unit());
        craters.push((Vec3::new(out.x, out.y, out.z.abs()), radius.min(0.1), 0.0));
    }
    const COUNT: usize = 7000;
    let mut discs = Vec::with_capacity(COUNT);
    for index in 0..COUNT {
        let z = 1.0 - (index as f32 + 0.5) / COUNT as f32 * 1.04;
        let ring = (1.0 - z * z).max(0.0).sqrt();
        let (sin, cos) = (index as f32 * 2.399_963_2).sin_cos();
        let p = Vec3::new(ring * cos, ring * sin, z);
        let rough = fbm3(p * 5.0, 4, 611);
        let sea = SEAS.iter().fold(0.0f32, |sum, &(x, y, radius)| {
            let d = (p - on_face(x, y)).length() / radius;
            sum + (-1.1 * d * d).exp()
        });
        let sea = smoothstep(0.33, 0.62, sea + 0.32 * rough);
        let mut albedo = 0.8 - 0.42 * sea + 0.16 * rough;
        let mut normal = p;
        for &(middle, radius, rays) in &craters {
            let away = p - middle;
            let t = away.length() / radius;
            if rays > 0.0 && t < 11.0 {
                // Splashes of pale dust, thrown out in streaks.
                let around = away.y.atan2(away.x);
                let streak = (0.5 + 0.5 * (around * 7.0 + 2.0 * (around * 3.0).sin()).sin()).powi(3);
                albedo += 0.24 * (-0.32 * t).exp() * (0.35 + streak) * smoothstep(0.6, 1.2, t) + 0.12 * smoothstep(1.2, 0.8, t);
            }
            if t < 3.0 {
                // A bowl with a raised rim.
                let slope = if t < 1.0 { 0.62 * t } else { -0.42 * (-(t - 1.0) * 3.2).exp() };
                normal = normal - away.normalized_or(p) * (slope * (1.0 - 0.55 * sea));
                albedo -= 0.05 * smoothstep(1.0, 0.7, t);
            }
        }
        let bump = Vec3::new(fbm3(p * 9.0, 3, 612), fbm3(p * 9.0, 3, 613), fbm3(p * 9.0, 3, 614));
        normal = (normal + bump * (0.22 - 0.16 * sea)).normalized_or(p);
        let tone = [albedo, albedo * (0.965 + 0.02 * sea), albedo * (0.9 + 0.09 * sea)];
        // A little overlap: no sky shows between them.
        discs.push(SourceSurfel::disc(p, normal, (TAU * 1.04 / COUNT as f32 / PI).sqrt() * 1.45, tone, Material::Moon));
    }
    discs
}

/// A streak: its head at +z, its tail trailing off towards -x.
fn meteor() -> Vec<SourceSurfel> {
    const LENGTH: f32 = 0.2;
    (0..192)
        .map(|index| {
            let t = index as f32 / 191.0;
            let (sin, cos) = (t * LENGTH).sin_cos();
            // Brightest just behind the head, then a long thinning tail.
            let fade = (1.0 - t).powf(1.4) * smoothstep(-0.06, 0.05, t);
            light(Vec3::new(-sin, 0.0, cos), 0.08 + 0.72 * fade, [0.8 + 0.2 * t, 0.95, 1.0 - 0.25 * t])
        })
        .collect()
}

/// The assets behind [`Bodies`], in the same order: stars, moon, meteor, planets.
pub fn assets(seed: u64) -> Vec<SurfelAsset> {
    // Where two lights share a pixel the brighter one is nearer, and wins.
    let stars = catalogue(seed).into_iter().map(|star| {
        let glow = glow(star.magnitude);
        light(star.direction * (1.0 - 0.02 * glow), glow, star.color)
    });
    let mut assets = vec![
        SurfelAsset::build("stars", stars.collect()),
        SurfelAsset::build("moon", moon(seed)),
        SurfelAsset::build("meteor", meteor()),
    ];
    assets.extend(PLANETS.iter().map(|planet| {
        SurfelAsset::build("planet", vec![light(Vec3::new(0.0, 0.0, 1.0), planet.glow, planet.color)])
    }));
    assets
}

/// Days since the first midnight.
fn days(environment: &Environment) -> f32 {
    environment.day + environment.hour / 24.0
}

/// How the fixed stars have turned: once a day around the pole, and once a year
/// more, so that every season has its own.
pub fn turn(environment: &Environment) -> [f32; 4] {
    let angle = (environment.hour - 6.0) / 24.0 * TAU + (environment.season / 4.0) * TAU;
    let east = Vec3::new(1.0, 0.0, 0.0);
    compose(quaternion(-POLE, angle), from_frame(east, POLE, east.cross(POLE)))
}

/// A point on the arc that sun, moon and planets share, this many radians east
/// of the sun: it rises, and sets, that much later.
fn on_arc(sun: Vec3, east_of_sun: f32) -> Vec3 {
    let west = sun.cross(POLE).normalized_or(Vec3::new(1.0, 0.0, 0.0));
    let along = west.cross(sun) * TILT.sin() - west * TILT.cos();
    sun * east_of_sun.cos() + along * east_of_sun.sin()
}

/// How far east of the sun a planet stands, from the circles both it and this
/// world run around it.
fn elongation(planet: &Planet, days: f32) -> f32 {
    let around = |radius: f32, start: f32| {
        let angle = start + days / YEAR * TAU / radius.powf(1.5);
        Vec3::new(angle.cos() * radius, angle.sin() * radius, 0.0)
    };
    let here = around(1.0, 0.0);
    let to = around(planet.orbit, planet.start) - here;
    let sun = -here;
    (sun.x * to.y - sun.y * to.x).atan2(sun.x * to.x + sun.y * to.y)
}

/// Age of the moon: 0 new, a quarter waxing half, a half full.
pub fn moon_age(environment: &Environment) -> f32 {
    (FIRST_MOON + days(environment) / MONTH).rem_euclid(1.0)
}

/// Share of the moon's face in sunlight.
pub fn moon_lit(environment: &Environment) -> f32 {
    0.5 - 0.5 * (moon_age(environment) * TAU).cos()
}

pub fn moon_direction(environment: &Environment) -> Vec3 {
    let age = moon_age(environment) * TAU;
    let sun = environment.sun_direction();
    let on = on_arc(sun, age);
    // Its own path leans a little, so it passes by the sun and not over it.
    let above = (on_arc(sun, age - 0.01).cross(on_arc(sun, age + 0.01))).normalized_or(POLE);
    (on + above * (0.09 * age.cos())).normalized_or(on)
}

/// How brightly the moon lights the land, 0 to 1. A half moon gives far less
/// than half the light of a full one, and a low one is dimmed by the air.
pub fn moonlight(environment: &Environment) -> f32 {
    moon_lit(environment).powf(1.6) * smoothstep(0.02, 0.3, moon_direction(environment).y)
}

/// How dark it is: 0 by day, 1 once the last light has gone.
pub fn night(environment: &Environment) -> f32 {
    smoothstep(0.02, -0.13, environment.sun_direction().y)
}

/// The one light that casts shadows: the sun, after dusk the moon, and without a
/// moon a breath of light from the stars overhead.
pub fn key_light(environment: &Environment) -> (Vec3, [f32; 3]) {
    let sun = environment.sun_direction();
    if sun.y > -0.06 {
        return (sun, sunlight(sun.y));
    }
    let dark = smoothstep(-0.06, -0.2, sun.y);
    let moon = moon_direction(environment);
    if moon.y > 0.02 {
        let strength = moonlight(environment) * dark;
        // Low, it reddens like the sun.
        let low = smoothstep(0.45, 0.05, moon.y);
        return (moon, [strength * (0.085 + 0.02 * low), strength * (0.105 - 0.02 * low), strength * (0.145 - 0.07 * low)]);
    }
    let strength = smoothstep(0.02, -0.12, moon.y) * dark;
    (Vec3::new(0.35, 0.87, 0.34), [0.006 * strength, 0.008 * strength, 0.012 * strength])
}

/// Sunlight that reaches the ground when the sun stands this high: the longer
/// its way through the air, the dimmer and redder. Matches shade.wesl.
pub fn sunlight(height: f32) -> [f32; 3] {
    let air = 1.0 / (height.max(0.0) + 0.045);
    let fade = smoothstep(-0.05, 0.035, height);
    // The same reddening the sky shader applies to a low sun.
    let high = smoothstep(-0.02, 0.36, height);
    let warm = [1.0, 0.62 + 0.38 * high, 0.3 + 0.7 * high];
    std::array::from_fn(|c| 21.0 * (-[0.055, 0.09, 0.175][c] * air).exp() * fade * warm[c])
}

/// Seconds between chances for a meteor, and how long one lasts.
const METEOR_EVERY: f32 = 11.0;
const METEOR_LASTS: f32 = 0.9;

fn meteor_at(time: f32) -> Option<([f32; 4], f32)> {
    let turn = (time / METEOR_EVERY).floor();
    let mut rng = Rng::new(hash3(turn as i32, 17, 0, 0x3E7E) as u64);
    let chance = rng.unit();
    let t = (time - turn * METEOR_EVERY - rng.unit() * (METEOR_EVERY - METEOR_LASTS)) / METEOR_LASTS;
    if chance > 0.4 || !(0.0..1.0).contains(&t) {
        return None;
    }
    let bearing = rng.unit() * TAU;
    let height = rng.range(0.3, 1.1);
    let from = Vec3::new(bearing.cos() * height.cos(), height.sin(), bearing.sin() * height.cos());
    // Down, and to one side.
    let side = from.cross(Vec3::new(0.0, 1.0, 0.0)).normalized_or(Vec3::new(1.0, 0.0, 0.0));
    let along = (side * rng.signed() * 1.6 - side.cross(from) * 0.8).normalized_or(side);
    let across = from.cross(along);
    let travelled = 0.42 * t * rng.range(0.7, 1.2);
    let start = from_frame(along, across, from);
    // Turning +z towards +x is a turn around +y.
    let moved = compose(start, quaternion(Vec3::new(0.0, 1.0, 0.0), travelled));
    Some((moved, smoothstep(0.0, 0.15, t) * smoothstep(1.0, 0.45, t)))
}

/// Everything in the sky at this moment, as seen from `eye`.
pub fn bodies(roots: &Bodies, environment: &Environment, eye: Vec3) -> Vec<Instance> {
    let [stars, moon, meteor, planets @ ..] = &roots.0[..] else {
        return Vec::new();
    };
    let body = |root: u32, rotation: [f32; 4], distance: f32, scale: f32, away: Vec3, kind: u32, opacity: f32| Instance {
        rotation,
        flags: Instance::SKY | if kind == MOON || kind == PLANET { Instance::MOVING } else { 0 } | ((opacity * 255.0) as u32) << Instance::SHAKE_SHIFT,
        ..Instance::new(eye + away * (DOME * distance), 0.0, DOME * scale, root, kind)
    };
    let mut list = Vec::with_capacity(MAX_BODIES);
    let sun = environment.sun_direction();
    let moon_at = moon_direction(environment);
    if moon_at.y > -0.05 {
        // The same face always looks this way, its north towards the pole.
        let front = -moon_at;
        let side = POLE.cross(front).normalized_or(Vec3::new(1.0, 0.0, 0.0));
        list.push(body(*moon, from_frame(side, front.cross(side), front), 0.93, MOON_SIZE * 0.93, moon_at, MOON, 1.0));
    }
    // By day there is nothing else to see, so nothing else is drawn.
    if sun.y > 0.06 {
        return list;
    }
    list.push(body(*stars, turn(environment), 1.0, 1.0, Vec3::ZERO, STAR, 1.0));
    let days = days(environment);
    for (planet, &root) in PLANETS.iter().zip(planets) {
        let at = on_arc(sun, elongation(planet, days));
        if at.y > -0.05 {
            let side = at.any_perpendicular();
            list.push(body(root, from_frame(side, at.cross(side), at), 0.0, 0.95, Vec3::ZERO, PLANET, 1.0));
        }
    }
    if let Some((rotation, glow)) = meteor_at(environment.time) {
        list.push(body(*meteor, rotation, 0.0, 0.91, Vec3::ZERO, METEOR, glow));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: f32, day: f32) -> Environment {
        Environment { hour, day, ..Environment::default() }
    }

    /// The hours from noon to the middle of the night, a minute apart.
    fn evening() -> impl Iterator<Item = f32> {
        (0..12 * 60).map(|minute| 12.0 + minute as f32 / 60.0)
    }

    fn brightness(environment: &Environment) -> f32 {
        let (direction, [r, g, b]) = key_light(environment);
        (0.2126 * r + 0.7152 * g + 0.0722 * b) * direction.y.max(0.0)
    }

    #[test]
    fn few_stars_are_bright_and_many_are_faint() {
        let stars = catalogue(7);
        assert_eq!(stars.len(), STARS);
        let brighter = |limit: f32| stars.iter().filter(|star| star.magnitude < limit).count() as f32;
        // A real sky has some fifteen.
        assert!((6.0..=20.0).contains(&brighter(1.0)), "{} of the first magnitude", brighter(1.0));
        for limit in [3.5, 4.5, 5.4] {
            let ratio = brighter(limit + 1.0) / brighter(limit);
            assert!((2.2..4.2).contains(&ratio), "{ratio} times as many at {limit}");
        }
        for star in &stars {
            assert!((star.direction.length() - 1.0).abs() < 1.0e-4 && star.color[0].max(star.color[2]) > 0.9);
        }
        // Blue ones and orange ones both, and white the most common.
        let blue = stars.iter().filter(|star| star.color[0] < 0.8).count();
        let orange = stars.iter().filter(|star| star.color[2] < 0.6).count();
        assert!(blue > STARS / 20 && orange > STARS / 20 && blue + orange < STARS * 2 / 3, "{blue} blue, {orange} orange");
    }

    #[test]
    fn faint_stars_crowd_along_the_galaxy_and_nothing_spoils_a_figure() {
        let stars = catalogue(7);
        let along = |limit: f32| {
            let faint: Vec<&Star> = stars.iter().filter(|star| star.magnitude > limit).collect();
            faint.iter().filter(|star| star.direction.dot(GALAXY_POLE).abs() < 0.25).count() as f32 / faint.len() as f32
        };
        assert!(along(4.0) > 0.4, "{}", along(4.0));
        for (right_ascension, declination, figure) in FIGURES {
            let middle = fixed(right_ascension, declination);
            let bright = stars.iter().filter(|star| star.magnitude < 3.7 && star.direction.dot(middle) > 0.976).count();
            assert!(bright <= figure.len());
        }
    }

    #[test]
    fn stars_turn_round_the_pole_once_a_day() {
        let place = |hour: f32, star: Vec3| super::super::scatter::rotate(turn(&at(hour, 0.0)), star);
        let pole = fixed(0.0, 90.0);
        for hour in [0.0, 5.0, 13.0, 21.5] {
            assert!((place(hour, pole) - POLE).length() < 1.0e-3);
        }
        let star = fixed(75.0, 18.0);
        assert!((place(3.0, star) - place(27.0, star)).length() < 1.0e-3);
        // They keep pace with the sun, or the sky would shear.
        let sun = |hour: f32| at(hour, 0.0).sun_direction();
        let angle = |hour: f32| place(hour, star).dot(sun(hour));
        // The sun's own path strays up to four degrees from an even clock.
        let angles: Vec<f32> = (0..24).map(|hour| angle(hour as f32)).collect();
        let spread = angles.iter().copied().fold(f32::MIN, f32::max) - angles.iter().copied().fold(f32::MAX, f32::min);
        assert!(spread < 0.15, "{spread}");
    }

    #[test]
    fn the_planets_keep_to_the_arc_of_sun_and_moon() {
        for day in 0..200 {
            let environment = at(22.0, day as f32);
            let sun = environment.sun_direction();
            let normal = on_arc(sun, 0.0).cross(on_arc(sun, 1.0)).normalized_or(POLE);
            assert!((on_arc(sun, 0.0) - sun).length() < 1.0e-4);
            for planet in &PLANETS {
                let east = elongation(planet, days(&environment));
                assert!(on_arc(sun, east).dot(normal).abs() < 1.0e-3);
                // The inner two never stray far from the sun.
                if planet.orbit < 1.0 {
                    assert!(east.abs() < planet.orbit.asin() + 0.02);
                }
            }
            assert!(moon_direction(&environment).dot(normal).abs() < 0.1);
        }
        // Some of them can be seen on the first evening.
        let first = at(20.5, 0.0);
        let up = PLANETS.iter().filter(|planet| on_arc(first.sun_direction(), elongation(planet, days(&first))).y > 0.1).count();
        assert!(up >= 2, "{up} planets up");
    }

    #[test]
    fn the_moon_goes_through_its_phases() {
        // Full on the first night, high around midnight, opposite the sun.
        let full = at(22.0, 0.0);
        assert!(moon_lit(&full) > 0.96 && moon_direction(&full).y > 0.4);
        assert!(moon_direction(&full).dot(full.sun_direction()) < -0.95);
        let lit: Vec<f32> = (0..=12).map(|day| moon_lit(&at(22.0, day as f32))).collect();
        assert!(lit.iter().any(|lit| *lit < 0.05) && (lit[0] - lit[12]).abs() < 0.01, "{lit:?}");
        // What is lit is the side towards the sun: the shader needs no more.
        for day in 0..12 {
            let environment = at(3.0, day as f32);
            let facing = 0.5 - 0.5 * moon_direction(&environment).dot(environment.sun_direction());
            assert!((facing - moon_lit(&environment)).abs() < 0.02);
        }
        // A waxing half moon stands high at sunset, a waning one at sunrise.
        assert!(moon_age(&at(18.0, 9.0)) < 0.5 && moon_direction(&at(18.0, 9.0)).y > 0.5);
        assert!(moon_age(&at(6.0, 3.0)) > 0.5 && moon_direction(&at(6.0, 3.0)).y > 0.5);
    }

    #[test]
    fn light_fades_steadily_through_dusk_and_never_jumps() {
        // Without a moon there is nothing to do but get darker.
        let new_moon = 6.8;
        let mut before = brightness(&at(12.0, new_moon));
        for hour in evening() {
            let now = brightness(&at(hour, new_moon));
            assert!(now <= before + 0.0081, "brighter at {hour}: {before} {now}");
            assert!(before - now < 0.25, "a jump at {hour}: {before} {now}");
            before = now;
        }
        for day in 0..12 {
            for hour in evening().filter(|hour| *hour > 18.5) {
                assert!(brightness(&at(hour, day as f32)) < 0.13, "a glaring night {day} at {hour}");
            }
        }
        // The full moon outshines the half moon by far, and both the stars.
        let night = |day: f32| brightness(&at(21.0, day));
        assert!(night(0.0) > 2.0 * night(9.0) && night(9.0) > 1.5 * night(new_moon) && night(new_moon) > 0.0);
    }

    #[test]
    fn low_sunlight_is_redder() {
        let ratio = |height: f32| sunlight(height)[0] / sunlight(height)[2];
        assert!(ratio(0.7) < 1.3 && ratio(0.17) > 2.5 && ratio(0.02) > ratio(0.17));
    }

    #[test]
    fn there_is_room_for_every_body_and_a_meteor_now_and_then() {
        use super::super::{clouds::{MAX_CLOUDS, MAX_FILLINGS}, renderer::{MAX_LIVE, MAX_PARTS}};
        const { assert!(MAX_CLOUDS + MAX_FILLINGS + MAX_PARTS + MAX_BODIES <= MAX_LIVE) };
        let roots = Bodies((0..3 + PLANETS.len() as u32).collect());
        for step in 0..500 {
            let environment = Environment { time: step as f32 * 0.7, ..at(step as f32 * 0.37 % 24.0, step as f32 / 60.0) };
            let list = bodies(&roots, &environment, Vec3::ZERO);
            assert!(list.len() <= MAX_BODIES);
            assert!(list.len() <= 1 || environment.sun_direction().y < 0.07, "nothing but the moon by day");
        }
        let seen = (0..6000).filter(|tenth| meteor_at(*tenth as f32 * 0.1).is_some()).count() as f32 / 6000.0;
        assert!((0.01..0.06).contains(&seen), "in the sky {seen} of the time");
        assert!(bodies(&Bodies::default(), &at(23.0, 0.0), Vec3::ZERO).is_empty());
    }
}
