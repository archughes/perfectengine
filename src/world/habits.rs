//! What the animals of `wildlife.rs` want, and where they find it.
//!
//! Hunger and tiredness rise by themselves; the hour, the weather and the tide
//! decide how fast. An animal looks at them whenever it is done with something
//! and picks what to do next. What there is to eat near every meadow, wood and
//! beach is looked up once per island.

use std::collections::HashMap;
use std::f32::consts::TAU;

use crate::geometry::implicit::Vec3;
use super::noise::Rng;
use super::renderer::Environment;
use super::scenes::World;

/// What the sky and the sea are doing, as far as an animal cares.
#[derive(Clone, Copy, Debug)]
pub(super) struct Day {
    pub hour: f32,
    /// Height of the sea.
    pub sea: f32,
    /// Too dark a sky or too much wind for thin wings.
    pub foul: bool,
    pub winter: bool,
}

impl Default for Day {
    fn default() -> Self {
        Self { hour: 11.0, sea: 0.0, foul: false, winter: false }
    }
}

impl Day {
    pub fn read(environment: &Environment) -> Self {
        Self {
            hour: environment.hour.rem_euclid(24.0),
            sea: environment.sea_level(),
            foul: environment.cloudiness > 0.94 || environment.wind > 1.3,
            winter: (1.55..2.7).contains(&environment.season.rem_euclid(4.0)),
        }
    }

    /// Time to sleep. Bold ones are up a little earlier and stay up longer.
    pub fn abed(&self, nature: Nature) -> bool {
        let shift = 0.8 * (nature.bold - 0.5);
        !(5.6 - shift..18.7 + shift).contains(&self.hour)
    }

    /// First light, when birds sing and deer come out to feed.
    pub fn dawn(&self) -> bool {
        (5.0..8.5).contains(&self.hour)
    }

    /// The last meal of the day.
    pub fn dusk(&self) -> bool {
        (16.8..19.2).contains(&self.hour)
    }

    /// Hot hours, best spent in the shade.
    pub fn noon(&self) -> bool {
        (11.5..14.3).contains(&self.hour) && !self.foul && !self.winter
    }

    /// The sea has drawn back from the lower beach.
    pub fn low_water(&self) -> bool {
        self.sea < -0.12
    }
}

/// Temperament, each from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub(super) struct Nature {
    pub bold: f32,
    pub lazy: f32,
}

impl Nature {
    pub fn born(seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x7E47);
        Self { bold: rng.unit(), lazy: rng.unit() }
    }

    /// How far from danger it already worries, 1 on average.
    pub fn nerve(self) -> f32 {
        1.2 - 0.4 * self.bold
    }

    pub fn word(self) -> &'static str {
        match self {
            Self { lazy, .. } if lazy > 0.7 => "lazy",
            Self { bold, .. } if bold > 0.66 => "bold",
            Self { bold, .. } if bold < 0.33 => "shy",
            _ => "calm",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Repose {
    Up,
    Resting,
    Asleep,
}

/// What an animal lacks, from 0 to 1, and how it has fared so far.
#[derive(Clone, Copy, Debug)]
pub(super) struct Needs {
    pub hunger: f32,
    pub tired: f32,
    pub meals: u32,
    pub rests: u32,
    pub nights: u32,
    repose: Repose,
}

impl Needs {
    pub fn born(seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x4EED);
        let (hunger, tired) = (rng.range(0.1, 0.75), rng.range(0.0, 0.6));
        Self { hunger, tired, meals: 0, rests: 0, nights: 0, repose: Repose::Up }
    }

    /// Another animal takes its place, neither hungry nor tired. The counts go
    /// on: they belong to the place.
    pub fn renew(&mut self) {
        (self.hunger, self.tired, self.repose) = (0.4, 0.2, Repose::Up);
    }

    /// Time awake and about.
    pub fn pass(&mut self, nature: Nature, day: &Day, seconds: f32) {
        self.repose = Repose::Up;
        let appetite = if day.dawn() || day.dusk() { 1.6 } else { 1.0 };
        let heavy = if day.noon() { 1.8 } else { 0.8 } * (0.7 + 0.6 * nature.lazy);
        self.hunger = (self.hunger + seconds * appetite / 230.0).min(1.0);
        self.tired = (self.tired + seconds * heavy / 260.0).min(1.0);
    }

    pub fn rest(&mut self, seconds: f32) {
        if self.repose == Repose::Up {
            self.repose = Repose::Resting;
            self.rests += 1;
        }
        self.hunger = (self.hunger + seconds / 500.0).min(1.0);
        self.tired = (self.tired - seconds / 45.0).max(0.0);
    }

    pub fn sleep(&mut self, seconds: f32) {
        if self.repose != Repose::Asleep {
            self.repose = Repose::Asleep;
            self.nights += 1;
        }
        // Everybody wakes up hungry, but nobody starves in bed.
        self.hunger = self.hunger.max((self.hunger + seconds / 400.0).min(0.7));
        self.tired = (self.tired - seconds / 60.0).max(0.0);
    }

    /// Takes in some food. True once it has had enough.
    pub fn eat(&mut self, amount: f32) -> bool {
        let hungry = self.hunger > 0.08;
        self.hunger = (self.hunger - amount).max(0.0);
        let full = self.hunger <= 0.08;
        self.meals += u32::from(hungry && full);
        full
    }

    /// Worth going somewhere for food; sooner at the usual meal times.
    pub fn peckish(&self, day: &Day) -> bool {
        self.hunger > if day.dawn() || day.dusk() { 0.35 } else { 0.55 }
    }

    /// Worth lying down for; sooner in the heat of the day.
    pub fn weary(&self, day: &Day) -> bool {
        self.tired > if day.noon() { 0.4 } else { 0.8 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Food {
    Bush,
    Willow,
    Flowers,
    Mushrooms,
    Seeds,
    /// Whatever crawls about on a branch.
    Bark,
    /// What the last high tide left.
    Drift,
    Pool,
}

/// One place to eat.
#[derive(Clone, Copy, Debug)]
pub(super) struct Plate {
    pub at: Vec3,
    /// From the middle to where the foliage ends.
    pub reach: f32,
    pub food: Food,
    /// The plant itself among the scenery, if there is one.
    pub plant: u32,
}

const NO_PLANT: u32 = u32::MAX;

/// Food and shade near every place an animal may live, nearest first.
#[derive(Debug, Default)]
pub(super) struct Larder {
    pub meadows: Vec<Vec<Plate>>,
    /// Under a big tree, one for each meadow.
    pub shade: Vec<Vec3>,
    pub woods: Vec<Vec<Plate>>,
    pub beaches: Vec<Vec<Plate>>,
}

const CELL: f32 = 24.0;

fn cell(p: Vec3) -> (i32, i32) {
    ((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
}

fn around<T: Copy>(grid: &HashMap<(i32, i32), Vec<T>>, center: Vec3, range: f32) -> impl Iterator<Item = T> + '_ {
    let reach = (range / CELL).ceil() as i32;
    let (cx, cz) = cell(center);
    (-reach..=reach)
        .flat_map(move |dz| (-reach..=reach).map(move |dx| (cx + dx, cz + dz)))
        .filter_map(|key| grid.get(&key))
        .flatten()
        .copied()
}

fn apart(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

/// Food within `range`: the nearest of each kind first, so that nobody lives
/// on bushes alone, then whatever else is close.
fn table(plates: &HashMap<(i32, i32), Vec<Plate>>, center: Vec3, range: f32, most: usize, foods: &[Food]) -> Vec<Plate> {
    let mut found: Vec<Plate> = around(plates, center, range)
        .filter(|plate| foods.contains(&plate.food) && apart(plate.at, center) < range)
        .collect();
    found.sort_by(|a, b| apart(a.at, center).total_cmp(&apart(b.at, center)));
    let mut chosen: Vec<Plate> = foods.iter().filter_map(|&food| found.iter().find(|plate| plate.food == food)).copied().collect();
    for plate in found {
        if chosen.len() < most && chosen.iter().all(|other| apart(other.at, plate.at) > 0.5) {
            chosen.push(plate);
        }
    }
    chosen
}

/// Level, dry ground beside a big tree with room for a herd to lie down.
fn shade(world: &World, trees: &HashMap<(i32, i32), Vec<Vec3>>, center: Vec3) -> Vec3 {
    let way = |side: usize| {
        let (sin, cos) = (side as f32 * TAU / 6.0).sin_cos();
        Vec3::new(cos, 0.0, sin)
    };
    let free = |p: Vec3| {
        let (height, gx, gz) = world.terrain.sample(p.x, p.z);
        height > 1.8 && gx * gx + gz * gz < 0.16 && world.colliders.touch(Vec3::new(p.x, height + 0.7, p.z), 0.5).is_none()
    };
    let mut found: Vec<Vec3> = around(trees, center, 58.0).filter(|tree| (9.0..58.0).contains(&apart(*tree, center))).collect();
    found.retain(|tree| (tree.y - center.y).abs() < 1.0 + 0.2 * apart(*tree, center));
    found.sort_by(|a, b| apart(*a, center).total_cmp(&apart(*b, center)));
    found
        .into_iter()
        .take(40)
        .flat_map(|tree| (0..6).map(move |side| tree + way(side) * 3.4))
        .find(|p| free(*p) && (0..6).all(|side| free(*p + way(side) * 2.0)))
        .unwrap_or(center)
}

impl Larder {
    pub fn stock(world: &World, meadows: &[Vec3], woods: &[Vec3], beaches: &[Vec3], seed: u64) -> Self {
        let names: HashMap<u32, &str> = world.assets.iter().map(|asset| (asset.root, asset.name.as_str())).collect();
        let mut plates: HashMap<(i32, i32), Vec<Plate>> = HashMap::new();
        let mut trees: HashMap<(i32, i32), Vec<Vec3>> = HashMap::new();
        for (id, instance) in world.instances.iter().enumerate() {
            let at = Vec3::new(instance.position[0], instance.position[1], instance.position[2]);
            let (food, reach) = match names.get(&instance.root).copied() {
                Some("bush") => (Food::Bush, world.colliders.solid(instance.root).map_or(0.6, |shape| shape.bounds().0)),
                Some("willow") => (Food::Willow, 1.9),
                Some("border") => (Food::Flowers, 0.62),
                Some("round bed") => (Food::Flowers, 1.3),
                Some("mushrooms") => (Food::Mushrooms, 1.0),
                Some("wrack") => (Food::Drift, 0.7),
                Some("oak" | "beech" | "maple" | "ancient" | "cherry" | "birch") => {
                    trees.entry(cell(at)).or_default().push(at);
                    continue;
                }
                _ => continue,
            };
            plates.entry(cell(at)).or_default().push(Plate { at, reach: reach * instance.scale, food, plant: id as u32 });
        }
        for pool in &world.terrain.pools {
            for side in 0..6 {
                let (sin, cos) = (side as f32 * TAU / 6.0).sin_cos();
                let (x, z) = (pool.x + cos * (pool.radius + 0.5), pool.z + sin * (pool.radius + 0.5));
                let at = Vec3::new(x, world.terrain.surface(x, z).0, z);
                plates.entry(cell(at)).or_default().push(Plate { at, reach: 0.4, food: Food::Pool, plant: NO_PLANT });
            }
        }
        let mut rng = Rng::new(seed ^ 0xF00D);
        let mut seeds = |wood: Vec3, table: &mut Vec<Plate>| {
            // Seeds lie wherever there is open ground.
            for _ in 0..40 {
                let (x, z) = (wood.x + rng.signed() * 18.0, wood.z + rng.signed() * 18.0);
                let at = Vec3::new(x, world.terrain.surface(x, z).0, z);
                if table.len() < 13 && at.y > 1.5 && world.colliders.touch(at + Vec3::new(0.0, 0.5, 0.0), 0.4).is_none() {
                    table.push(Plate { at, reach: 0.5, food: Food::Seeds, plant: NO_PLANT });
                }
            }
        };
        Self {
            meadows: meadows
                .iter()
                .map(|p| {
                    let mut found = table(&plates, *p, 42.0, 14, &[Food::Bush, Food::Flowers, Food::Willow, Food::Mushrooms]);
                    // Not up a cliff.
                    found.retain(|plate| (plate.at.y - p.y).abs() < 1.0 + 0.2 * apart(plate.at, *p));
                    found.truncate(9);
                    found
                })
                .collect(),
            shade: meadows.iter().map(|p| shade(world, &trees, *p)).collect(),
            beaches: beaches.iter().map(|p| table(&plates, *p, 15.0, 12, &[Food::Pool, Food::Drift])).collect(),
            woods: woods
                .iter()
                .map(|wood| {
                    let mut found = table(&plates, *wood, 24.0, 8, &[Food::Bush, Food::Mushrooms, Food::Flowers]);
                    seeds(*wood, &mut found);
                    found
                })
                .collect(),
        }
    }
}

/// What an animal nearby is up to, for anyone who wants to tell the player.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    pub kind: &'static str,
    pub at: Vec3,
    pub distance: f32,
    /// "bold", "shy", "lazy" or "calm".
    pub temper: &'static str,
    /// Such as "browsing its favourite bush".
    pub doing: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hour_decides_when_to_eat_rest_and_sleep() {
        let nature = Nature { bold: 0.5, lazy: 0.5 };
        let at = |hour: f32| Day { hour, ..Day::default() };
        assert!(at(23.0).abed(nature) && at(3.0).abed(nature) && !at(12.0).abed(nature));
        let mut needs = Needs { hunger: 0.4, tired: 0.5, ..Needs::born(1) };
        assert!(needs.peckish(&at(7.0)) && !needs.peckish(&at(10.0)));
        assert!(needs.weary(&at(13.0)) && !needs.weary(&at(16.0)));
        assert!(!needs.eat(0.1) && needs.eat(0.9) && needs.eat(0.9));
        assert_eq!(needs.meals, 1);
        for _ in 0..100 {
            needs.sleep(100.0);
        }
        assert!(needs.nights == 1 && needs.hunger <= 0.7 && needs.tired == 0.0);
    }

    #[test]
    fn a_storm_and_low_water_are_noticed() {
        let calm = Day::read(&Environment::default());
        assert!(!calm.foul && !calm.winter);
        assert!(Day::read(&Environment { wind: 1.8, ..Environment::default() }).foul);
        assert!(Day::read(&Environment { hour: 10.0, ..Environment::default() }).low_water());
        assert!(!Day::read(&Environment { hour: 4.0, ..Environment::default() }).low_water());
    }
}
