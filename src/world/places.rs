//! Named places of a world, how to arrive at them, and what is near someone.

use super::collide::Colliders;
use super::play::Play;
use super::scenes::World;
use super::terrain::Terrain;
use super::tree::Species;
use crate::geometry::implicit::Vec3;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);
/// Scenery there is too much of to be a landmark.
const COMMON: [&str; 6] = ["rock", "crag", "wrack", "border", "round bed", "path"];

#[derive(Clone, Debug)]
pub struct Place {
    pub name: String,
    pub at: Vec3,
    /// How far away to stand, and the way to face; None faces the place.
    apart: f32,
    facing: Option<f32>,
}

fn level(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

fn position(instance: &super::scatter::Instance) -> Vec3 {
    Vec3::new(instance.position[0], instance.position[1], instance.position[2])
}

/// Camera yaw from one point to another.
pub fn heading(from: Vec3, to: Vec3) -> f32 {
    (to.x - from.x).atan2(from.z - to.z)
}

/// Where something is for someone looking along `yaw`.
pub fn bearing(from: Vec3, yaw: f32, to: Vec3) -> &'static str {
    use std::f32::consts::{PI, TAU};
    let turn = (heading(from, to) - yaw + PI).rem_euclid(TAU) - PI;
    match turn.abs() {
        turn if turn < PI * 0.25 => "ahead",
        turn if turn > PI * 0.75 => "behind",
        _ if turn < 0.0 => "to the left",
        _ => "to the right",
    }
}

/// Every place `go` knows, nearest to the start first where there are several.
pub fn all(world: &World) -> Vec<Place> {
    let start = world.start.0;
    let mut places = vec![Place { name: "glade".to_owned(), at: start, apart: 0.0, facing: Some(world.start.1) }];
    if let Some((at, facing)) = beach(&world.terrain, start) {
        places.push(Place { name: "beach".to_owned(), at, apart: 0.0, facing: Some(facing) });
    }
    if let Some(pool) = world.terrain.pools.iter().min_by(|a, b| (a.x - start.x).hypot(a.z - start.z).total_cmp(&(b.x - start.x).hypot(b.z - start.z))) {
        places.push(Place { name: "pool".to_owned(), at: Vec3::new(pool.x, pool.level, pool.z), apart: pool.radius + 1.6, facing: None });
    }
    if let Some(tea) = &world.tea {
        places.push(Place { name: "tea".to_owned(), at: tea.seat, apart: 2.6, facing: None });
    }
    if let Some(boat) = &world.boat {
        places.push(Place { name: "boat".to_owned(), at: boat.position, apart: 2.6, facing: None });
    }
    let distance = |instance: &super::scatter::Instance| level(position(instance) - start).length();
    for asset in &world.assets {
        let name = asset.name.as_str();
        let common = COMMON.contains(&name) || name.starts_with("pool ") || name.starts_with("boat ") || Species::ALL.iter().any(|species| species.name() == name && name != "ancient");
        if common || places.iter().any(|place| place.name == name) {
            continue;
        }
        let same = |instance: &&super::scatter::Instance| world.assets.iter().any(|other| other.name == name && other.root == instance.root);
        let Some(nearest) = world.instances.iter().filter(|instance| instance.flags & super::scatter::Instance::HIDDEN == 0).filter(same).min_by(|a, b| distance(a).total_cmp(&distance(b))) else { continue };
        let reach = world.colliders.solid(asset.root).map_or(0.5, |shape| shape.bounds().0.min(6.0) * nearest.scale);
        places.push(Place { name: name.to_owned(), at: position(nearest), apart: reach + 2.4, facing: None });
    }
    places
}

/// Level sand just above the sea, and the way to the water.
fn beach(terrain: &Terrain, start: Vec3) -> Option<(Vec3, f32)> {
    const STEP: f32 = 10.0;
    let side = (terrain.size / STEP) as i32 / 2 - 4;
    (-side..=side)
        .flat_map(|row| (-side..=side).map(move |column| (column as f32 * STEP, row as f32 * STEP)))
        .filter_map(|(x, z)| {
            let (height, gx, gz) = terrain.sample(x, z);
            let slope = (gx * gx + gz * gz).sqrt();
            let sea = Vec3::new(-gx, 0.0, -gz) / slope.max(1.0e-4);
            let sandy = (0.8..1.8).contains(&height) && (0.01..0.2).contains(&slope)
                && terrain.height(x + sea.x * 30.0, z + sea.z * 30.0) < -0.8;
            sandy.then(|| (Vec3::new(x, height, z), sea.x.atan2(-sea.z)))
        })
        .min_by(|a, b| level(a.0 - start).length().total_cmp(&level(b.0 - start).length()))
}

/// Somewhere to stand near a point: on open ground, dry if possible, with a
/// free view of it. Returns the spot and the heading.
pub fn arrive(terrain: &Terrain, colliders: &Colliders, sea: f32, place: &Place) -> (Vec3, f32) {
    let home = place.facing.unwrap_or(0.0);
    let mut best = (f32::NEG_INFINITY, place.at, home);
    for ring in 0..5 {
        for step in 0..24 {
            let angle = home + step as f32 * std::f32::consts::TAU / 24.0;
            let reach = place.apart + ring as f32 * 0.9;
            let (x, z) = (place.at.x + angle.sin() * reach, place.at.z + angle.cos() * reach);
            let (height, gx, gz) = terrain.surface(x, z);
            let spot = Vec3::new(x, height, z);
            let crowded = [0.3, 0.9, 1.5].into_iter().any(|up| colliders.touch(spot + UP * up, 0.4).is_some());
            let slope = (gx * gx + gz * gz).sqrt();
            // Looking at it over open ground beats standing close to it.
            let to = place.at + UP * 1.0 - (spot + UP * 1.5);
            let clear = colliders.sweep(terrain, spot + UP * 1.5, to.normalized_or(UP), 0.1, (to.length() - 1.0).max(0.1));
            let blocked = place.apart > 0.0 && clear < to.length() * 0.5;
            let score = -(ring as f32)
                - if crowded { 50.0 } else { 0.0 }
                - if height < sea + 0.1 { 20.0 + sea - height } else { 0.0 }
                - (slope - 0.25).max(0.0) * 12.0
                - if blocked { 8.0 } else { 0.0 };
            if score > best.0 {
                best = (score, spot, place.facing.unwrap_or_else(|| heading(spot, place.at)));
            }
        }
        if best.0 > -0.5 {
            break;
        }
    }
    (best.1, best.2)
}

/// The nearest thing of each kind around a point: name, place and distance.
pub fn nearest(world: &World, play: &Play, from: Vec3, count: usize) -> Vec<(String, Vec3, f32)> {
    const RANGE: f32 = 60.0;
    let mut found: Vec<(String, Vec3, f32)> = Vec::new();
    let names: std::collections::HashMap<u32, &str> = world.assets.iter().map(|asset| (asset.root, asset.name.as_str())).collect();
    let hidden = super::scatter::Instance::HIDDEN | super::scatter::Instance::GHOST;
    let boat = play.boat.iter().flat_map(|boat| boat.instances(play.player.sea));
    let moving: Vec<_> = play.wildlife.instances().chain(boat).filter(|part| part.flags & hidden == 0).collect();
    for instance in world.instances.iter().filter(|instance| instance.flags & hidden == 0).chain(&moving) {
        let at = position(instance);
        let distance = level(at - from).length();
        if distance > RANGE {
            continue;
        }
        // Parts of animals are called "gull wing" and the like.
        let Some(name) = names.get(&instance.root).copied().filter(|name| *name != "petals") else { continue };
        let name = match name.split(' ').next().unwrap_or(name) {
            kind @ ("boat" | "gull" | "crab" | "robin" | "tit" | "deer") => kind,
            "doe" | "stag" => "deer",
            "monarch" | "white" | "blue" | "brimstone" => "butterfly",
            // Creatures of the pools are numbered by kind: "pool star 2".
            "pool" => name.trim_start_matches("pool ").trim_end_matches(|c: char| c.is_ascii_digit() || c == ' '),
            _ => name,
        };
        match found.iter_mut().find(|other| other.0 == name) {
            Some(other) if distance < other.2 => (other.1, other.2) = (at, distance),
            Some(_) => {}
            None => found.push((name.to_owned(), at, distance)),
        }
    }
    found.sort_by(|a, b| a.2.total_cmp(&b.2));
    found.truncate(count);
    found
}

/// The place someone named, or the open ground at given coordinates.
pub fn at(terrain: &Terrain, x: f32, y: Option<f32>, z: f32) -> Vec3 {
    let ground = terrain.height(x, z).max(-1.0);
    Vec3::new(x, y.map_or(ground, |y| y.max(ground)), z)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::world::scenes::Scene;
    use std::sync::OnceLock;

    /// Building an island takes a while, so tests share one.
    pub fn island() -> &'static World {
        static WORLD: OnceLock<World> = OnceLock::new();
        WORLD.get_or_init(|| World::build(&Scene::Island, 7).unwrap())
    }

    #[test]
    fn bearings_are_relative_to_the_view() {
        let here = Vec3::ZERO;
        for (to, yaw, expected) in [
            (Vec3::new(0.0, 0.0, -5.0), 0.0, "ahead"),
            (Vec3::new(5.0, 0.0, 0.0), 0.0, "to the right"),
            (Vec3::new(-5.0, 0.0, 0.0), 0.0, "to the left"),
            (Vec3::new(0.0, 0.0, 5.0), 6.0, "behind"),
            (Vec3::new(5.0, 0.0, 0.0), 1.57, "ahead"),
        ] {
            assert_eq!(bearing(here, yaw, to), expected, "{to:?} {yaw}");
        }
    }

    #[test]
    fn every_place_on_the_island_can_be_visited() {
        let world = island();
        let places = all(world);
        let names: Vec<_> = places.iter().map(|place| place.name.as_str()).collect();
        println!("{names:?}");
        for name in ["glade", "beach", "pool", "tea", "torii", "boat", "ruin", "teapot"] {
            assert!(names.contains(&name), "{name}: {names:?}");
        }
        assert!(!names.contains(&"shell"), "a hidden thing is no place");
        for place in &places {
            let (spot, heading) = arrive(&world.terrain, &world.colliders, 0.0, place);
            assert!(heading.is_finite());
            assert!(spot.y > -0.6, "{} is under water: {spot:?}", place.name);
            assert!(world.colliders.touch(spot + UP * 0.9, 0.27).is_none(), "{} is inside something", place.name);
            assert!(level(spot - place.at).length() < place.apart + 4.0, "{}", place.name);
        }
    }
}
