//! Tunnels in the sand.
//!
//! The ground is a height field, which cannot overhang. Where somebody digs
//! sideways, a sparse grid of distances says what has been hollowed out. Its
//! walls are skinned with surfels a piece at a time, the ground above is left
//! out where the hollow breaks through it (`open` in sand.rs), and feet, heads
//! and cameras ask the same grid where they can go.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::geometry::implicit::Vec3;
use super::asset::{Material, SourceSurfel, SurfelAsset};
use super::noise::{fbm3, smoothstep};
use super::sand::{deep, diggable, Load, CELL, DAMP};
use super::terrain::Terrain;

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// Metres between grid points, and grid cells along the side of a block.
const GRID: f32 = 0.1;
const SIDE: i32 = 16;
/// Distances further than this from a wall are all the same.
const FAR: f32 = 0.3;
/// Blocks there is room for, and surfels in each.
pub const BLOCKS: usize = 40;
pub const BLOCK_SURFELS: usize = 9000;
/// Surfel spacing on the walls.
const SKIN: f32 = GRID / 3.0;
/// Half the width of a tunnel, and its height.
const HALF: f32 = 0.47;
const TALL: f32 = 1.3;
/// How far off the blade reaches a wall.
const REACH: f32 = 1.3;
/// How far one stroke drives it forward.
const BITE: f32 = 0.2;
/// Less sand than this overhead and it is a trench, not a tunnel.
const COVER: f32 = 0.34;
/// The widest roof damp sand carries.
const SPAN: f32 = 1.75;

type Key = (i32, i32, i32);

struct Block {
    key: Key,
    /// Distance to the hollow at each grid point: negative inside it.
    to: Vec<f32>,
    stale: bool,
}

#[derive(Default)]
struct Hollow {
    blocks: Vec<Block>,
    index: HashMap<Key, usize>,
    since: f32,
    /// The block to look over next.
    turn: usize,
    reset: bool,
}

/// Everything hollowed out of one world. Costs nothing while there is nothing.
#[derive(Default)]
pub struct Cave {
    used: AtomicBool,
    hollow: RwLock<Hollow>,
}

/// A block to draw: which one, where its corner is, and its walls. None if
/// there is nothing left to see.
pub type Skin = (usize, Vec3, Option<SurfelAsset>);

fn split(x: i32, y: i32, z: i32) -> (Key, usize) {
    let key = (x.div_euclid(SIDE), y.div_euclid(SIDE), z.div_euclid(SIDE));
    (key, ((y.rem_euclid(SIDE) * SIDE + z.rem_euclid(SIDE)) * SIDE + x.rem_euclid(SIDE)) as usize)
}

fn point(x: i32, y: i32, z: i32) -> Vec3 {
    Vec3::new(x as f32, y as f32, z as f32) * GRID
}

/// How much of the cell around a grid point is still sand.
fn solid(to: f32) -> f32 {
    (0.5 + to / GRID).clamp(0.0, 1.0)
}

impl Hollow {
    fn at(&self, x: i32, y: i32, z: i32) -> f32 {
        let (key, at) = split(x, y, z);
        self.index.get(&key).map_or(FAR, |&block| self.blocks[block].to[at])
    }

    fn distance(&self, p: Vec3) -> f32 {
        let q = p / GRID;
        let (x, y, z) = (q.x.floor(), q.y.floor(), q.z.floor());
        let (fx, fy, fz) = (q.x - x, q.y - y, q.z - z);
        let (x, y, z) = (x as i32, y as i32, z as i32);
        let (key, _) = split(x, y, z);
        if !self.index.contains_key(&key) && !self.index.contains_key(&split(x + 1, y + 1, z + 1).0) && self.at(x, y, z) >= FAR
            && self.at(x + 1, y, z) >= FAR && self.at(x, y + 1, z) >= FAR && self.at(x, y, z + 1) >= FAR {
            return FAR;
        }
        let mut sum = 0.0;
        for corner in 0..8 {
            let (i, j, k) = (corner & 1, corner >> 1 & 1, corner >> 2);
            let weight = |f: f32, far: i32| if far == 1 { f } else { 1.0 - f };
            sum += self.at(x + i, y + j, z + k) * weight(fx, i) * weight(fy, j) * weight(fz, k);
        }
        sum
    }

    /// Points away from the hollow.
    fn gradient(&self, p: Vec3) -> Vec3 {
        const E: f32 = 0.05;
        let along = |axis: Vec3| self.distance(p + axis * E) - self.distance(p - axis * E);
        Vec3::new(along(Vec3::new(1.0, 0.0, 0.0)), along(UP), along(Vec3::new(0.0, 0.0, 1.0)))
    }

    /// Changes the distances in a box and returns how many cubic metres of sand
    /// that took out from under the surface. None if there is no room.
    fn change(&mut self, terrain: &Terrain, low: Vec3, high: Vec3, to: impl Fn(Vec3, f32) -> f32) -> Option<f32> {
        let index = |v: f32| (v / GRID).round() as i32;
        let mut news = Vec::new();
        let mut taken = 0.0;
        let mut fresh = std::collections::HashSet::new();
        for z in index(low.z)..=index(high.z) {
            for x in index(low.x)..=index(high.x) {
                let mut surface = None;
                for y in index(low.y)..=index(high.y) {
                    let was = self.at(x, y, z);
                    let p = point(x, y, z);
                    let now = to(p, was).clamp(-FAR, FAR);
                    if (now - was).abs() < 1.0e-4 {
                        continue;
                    }
                    let top = *surface.get_or_insert_with(|| terrain.surface(p.x, p.z).0);
                    taken += (solid(was) - solid(now)) * solid(top - p.y) * GRID.powi(3);
                    let (key, _) = split(x, y, z);
                    if !self.index.contains_key(&key) {
                        fresh.insert(key);
                    }
                    news.push((x, y, z, now));
                }
            }
        }
        if self.blocks.len() + fresh.len() > BLOCKS {
            return None;
        }
        for key in fresh {
            self.index.insert(key, self.blocks.len());
            self.blocks.push(Block { key, to: vec![FAR; (SIDE * SIDE * SIDE) as usize], stale: true });
        }
        for (x, y, z, now) in news {
            let (key, at) = split(x, y, z);
            let block = self.index[&key];
            self.blocks[block].to[at] = now;
            // The block before this one in any direction looks across the seam.
            for corner in 0..8 {
                if let Some(&block) = self.index.get(&split(x - (corner & 1), y - (corner >> 1 & 1), z - (corner >> 2)).0) {
                    self.blocks[block].stale = true;
                }
            }
        }
        Some(taken)
    }

    /// Free height above a point, up to `limit`.
    fn headroom(&self, terrain: &Terrain, p: Vec3, limit: f32) -> f32 {
        let top = terrain.surface(p.x, p.z).0;
        let mut up = 0.0;
        while up < limit {
            let y = p.y + up;
            if y > top {
                return limit;
            }
            if self.distance(Vec3::new(p.x, y, p.z)) > 0.0 {
                return up;
            }
            up += 0.04;
        }
        limit
    }

    /// The walls inside one block, relative to its corner.
    fn skin(&self, terrain: &Terrain, block: usize) -> Option<SurfelAsset> {
        let (kx, ky, kz) = self.blocks[block].key;
        let corner = point(kx * SIDE, ky * SIDE, kz * SIDE);
        let mut surfels = Vec::new();
        for z in 0..SIDE {
            for x in 0..SIDE {
                let mut top = None;
                for y in 0..SIDE {
                    let (gx, gy, gz) = (kx * SIDE + x, ky * SIDE + y, kz * SIDE + z);
                    let ends = (0..8).map(|c| self.at(gx + (c & 1), gy + (c >> 1 & 1), gz + (c >> 2))).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
                    if ends.0 > 0.0 || ends.1 <= 0.0 {
                        continue;
                    }
                    let cell = point(gx, gy, gz);
                    let top = *top.get_or_insert_with(|| terrain.surface(cell.x + 0.5 * GRID, cell.z + 0.5 * GRID).0);
                    if cell.y > top + 0.2 {
                        continue;
                    }
                    let shade = self.daylight(terrain, cell + Vec3::new(0.5, 0.5, 0.5) * GRID);
                    self.cover(terrain, cell, top, shade, corner, &mut surfels);
                }
            }
        }
        surfels.truncate(BLOCK_SURFELS * 3 / 4);
        (!surfels.is_empty()).then(|| SurfelAsset::build("tunnel wall", surfels))
    }

    /// Lays surfels on the wall inside one grid cell.
    fn cover(&self, terrain: &Terrain, cell: Vec3, top: f32, shade: f32, corner: Vec3, out: &mut Vec<SourceSurfel>) {
        for index in 0..27 {
            let sub = cell + (Vec3::new((index % 3) as f32, (index / 3 % 3) as f32, (index / 9) as f32) + Vec3::new(0.5, 0.5, 0.5)) * SKIN;
            let first = self.distance(sub);
            if first.abs() > SKIN * 1.1 {
                continue;
            }
            let mut p = sub;
            for _ in 0..2 {
                let slope = self.gradient(p) / 0.1;
                p = p - slope * (self.distance(p) / slope.dot(slope).max(0.2));
            }
            let off = (p - sub).abs();
            if off.x.max(off.y).max(off.z) > SKIN * 0.52 {
                continue;
            }
            if p.y > top - 0.12 && p.y > terrain.surface(p.x, p.z).0 + 0.008 {
                continue;
            }
            let outward = self.gradient(p).normalized_or(UP);
            // The marks the blade left, and the grit between them.
            let relief = |p: Vec3| 0.02 * fbm3(p * 3.7, 3, 95) + 0.012 * fbm3(Vec3::new(p.x * 9.0, p.y * 4.0, p.z * 9.0), 2, 96);
            let here = relief(p);
            let bend = Vec3::new(relief(p + Vec3::new(0.02, 0.0, 0.0)) - here, relief(p + UP * 0.02) - here, relief(p + Vec3::new(0.0, 0.0, 0.02)) - here) / 0.02;
            let normal = (-outward - (bend - outward * bend.dot(outward)) * 1.6).normalized_or(-outward);
            let damp = (deep(top - p.y) / DAMP).max(0.0);
            let layer = fbm3(Vec3::new(p.x * 0.8, p.y * 13.0, p.z * 0.8), 3, 97);
            let fine = fbm3(p * 70.0, 2, 98);
            let tone = 1.0 + 0.3 * layer + 0.14 * fine + 5.0 * here;
            let color: [f32; 3] = std::array::from_fn(|c| ([0.46, 0.38, 0.26][c] * (1.0 - damp) + [0.33, 0.258, 0.172][c] * damp) * tone);
            out.push(SourceSurfel {
                ao: shade,
                ..SourceSurfel::disc(p - outward * here - corner, normal, SKIN * 0.92, color, Material::Solid)
            });
        }
    }

    /// Share of the light outside that finds its way here.
    fn daylight(&self, terrain: &Terrain, from: Vec3) -> f32 {
        let from = from - self.gradient(from).normalized_or(UP) * 0.12;
        const RAYS: usize = 12;
        let mut seen = 0.0;
        for ray in 0..RAYS {
            let y = 0.95 - 1.1 * (ray as f32 + 0.5) / RAYS as f32;
            let (sin, cos) = (ray as f32 * 2.399_963).sin_cos();
            let flat = (1.0 - y * y).sqrt();
            let direction = Vec3::new(cos * flat, y, sin * flat);
            let mut along = 0.1;
            while along < 5.0 {
                let p = from + direction * along;
                if p.y > terrain.surface(p.x, p.z).0 {
                    seen += 1.0 - 0.12 * along;
                    break;
                }
                let to = self.distance(p);
                if to > 0.0 {
                    break;
                }
                along += (-to).max(0.08);
            }
        }
        // Some of it goes on from wall to wall.
        (0.3 + 1.3 * seen / RAYS as f32).min(1.0)
    }
}

impl Cave {
    fn read(&self) -> Option<RwLockReadGuard<'_, Hollow>> {
        self.used.load(Ordering::Acquire).then(|| self.hollow.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn write(&self) -> RwLockWriteGuard<'_, Hollow> {
        self.used.store(true, Ordering::Release);
        self.hollow.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Distance from a point inside a hollow to its wall; negative in the sand
    /// around it, and the lowest number there is away from any hollow.
    pub fn room(&self, p: Vec3) -> f32 {
        self.read().map(|hollow| -hollow.distance(p)).filter(|room| *room > -FAR).unwrap_or(f32::MIN)
    }

    /// Is this under a roof of sand?
    pub fn is_inside(&self, terrain: &Terrain, p: Vec3) -> bool {
        self.read().is_some_and(|hollow| hollow.distance(p) < 0.0 && hollow.headroom(terrain, p, 3.0) < 3.0)
    }

    /// The ground under something that is at height `y`: the floor of a tunnel,
    /// if it is in one. None where there is just the surface.
    pub fn floor(&self, terrain: &Terrain, x: f32, y: f32, z: f32) -> Option<f32> {
        let hollow = self.read()?;
        let top = terrain.surface(x, z).0;
        let free = |y: f32| y > top || hollow.distance(Vec3::new(x, y, z)) < 0.0;
        let mut high = y + 0.55;
        if hollow.distance(Vec3::new(x, high.min(top - 0.02), z)) >= 0.0 && hollow.distance(Vec3::new(x, y.min(top - 0.02), z)) >= 0.0 {
            return None;
        }
        if !free(high) {
            // Head in the roof or in a wall: go by the feet.
            high = y + 0.1;
            if !free(high) {
                return None;
            }
        }
        for _ in 0..80 {
            let low = high - 0.06;
            if !free(low) {
                let (mut a, mut b) = (low, high);
                for _ in 0..6 {
                    let middle = 0.5 * (a + b);
                    if free(middle) { b = middle } else { a = middle }
                }
                return Some(b);
            }
            high = low;
        }
        None
    }

    /// Free height above somebody's knees, up to `limit`.
    pub fn headroom(&self, terrain: &Terrain, feet: Vec3, limit: f32) -> f32 {
        self.read().map_or(limit, |hollow| 0.4 + hollow.headroom(terrain, feet + UP * 0.4, limit - 0.4))
    }

    /// Pushes a sphere out of the walls, sideways.
    pub fn press(&self, terrain: &Terrain, center: Vec3, radius: f32) -> Vec3 {
        let Some(hollow) = self.read() else { return Vec3::ZERO };
        let to = hollow.distance(center);
        if to >= FAR || to <= -radius || center.y > terrain.surface(center.x, center.z).0 {
            return Vec3::ZERO;
        }
        let out = hollow.gradient(center);
        let flat = Vec3::new(out.x, 0.0, out.z);
        // Floors and roofs do not push sideways.
        if flat.length() < 0.5 * out.length() {
            return Vec3::ZERO;
        }
        -flat.normalized_or(Vec3::ZERO) * (to + radius)
    }

    /// Whether digging ahead from here means driving a tunnel: there is a bank,
    /// or she stands in what she has dug.
    pub fn faces_bank(&self, terrain: &Terrain, feet: Vec3, forward: Vec3) -> bool {
        let ahead = feet + forward * 1.6;
        self.room(feet + UP * 0.5) > 0.0
            || (terrain.surface(ahead.x, ahead.z).0 - feet.y > 0.5 && self.face(terrain, feet, forward, 0.0).is_some_and(|face| face < REACH))
    }

    /// How far ahead the wall is, at the height of her knees.
    fn face(&self, terrain: &Terrain, feet: Vec3, forward: Vec3, slope: f32) -> Option<f32> {
        let hollow = self.read();
        (2..30).map(|step| step as f32 * 0.05).find(|&along| {
            let p = feet + forward * along + UP * (0.45 + slope * along);
            p.y < terrain.surface(p.x, p.z).0 && hollow.as_ref().is_none_or(|hollow| hollow.distance(p) > 0.0)
        })
    }

    /// Drives a tunnel one stroke further from where she stands, rising by
    /// `slope` metres for each metre ahead. Returns the sand that came out, or
    /// None if the blade reaches no wall.
    pub fn bite(&self, terrain: &Terrain, feet: Vec3, forward: Vec3, slope: f32) -> Option<Load> {
        let face = self.face(terrain, feet, forward, slope).filter(|&face| face < REACH)?;
        let tip = feet + forward * (face + BITE - HALF * 0.6);
        let end = feet + forward * (face + BITE);
        if !diggable(terrain, end.x, end.z) {
            return None;
        }
        let shape = |p: Vec3, top: f32| {
            // Distance to the line she has been walking along.
            let along = ((p - feet).dot(forward)).clamp(-0.1, (tip - feet).dot(forward).max(0.0));
            let line = feet + forward * along;
            let aside = (p.x - line.x).hypot(p.z - line.z);
            let high = p.y - feet.y - slope * along.max(0.0);
            let rough = 0.05 * fbm3(p * 2.3, 2, 94);
            // Even underfoot, or it would creep with every stroke.
            let floor = -high;
            let arch = (aside.hypot((high - (TALL - HALF)).max(0.0)) - HALF + rough).max(floor);
            // Without enough overhead it all comes down: a trench.
            let thin = (top - p.y + high - TALL - COVER) * 0.8;
            arch.min((aside - HALF + rough).max(thin).max(floor))
        };
        let reach = Vec3::new(HALF + FAR, 0.0, HALF + FAR);
        let bounds = |pick: fn(f32, f32) -> f32| Vec3::new(pick(feet.x, tip.x), feet.y, pick(feet.z, tip.z));
        let low = bounds(f32::min) - reach - UP * (FAR + (-slope).max(0.0) * REACH);
        let high = bounds(f32::max) + reach;
        let highest = (0..9).map(|i| terrain.surface(feet.x + (i % 3 - 1) as f32 * 0.5 + forward.x * 0.6, feet.z + (i / 3 - 1) as f32 * 0.5 + forward.z * 0.6).0).fold(f32::MIN, f32::max);
        let high = Vec3::new(high.x, feet.y + (highest - feet.y + 0.4).clamp(TALL + FAR, TALL + COVER + 0.7) + slope.max(0.0) * REACH, high.z);
        // Tops are asked for over and over, one column at a time.
        let tops: std::cell::RefCell<HashMap<(i32, i32), f32>> = Default::default();
        let taken = self.write().change(terrain, low, high, |p, was| {
            let key = ((p.x / GRID).round() as i32, (p.z / GRID).round() as i32);
            let top = *tops.borrow_mut().entry(key).or_insert_with(|| terrain.surface(p.x, p.z).0);
            was.min(shape(p, top))
        })?;
        self.break_through(terrain, low, high);
        let cover = terrain.surface(end.x, end.z).0 - feet.y - slope * face - 0.6;
        Some(Load::of(taken.max(0.0), deep(cover)))
    }

    /// Leaves the ground out wherever the hollow reaches it.
    fn break_through(&self, terrain: &Terrain, low: Vec3, high: Vec3) {
        let cell = |v: f32| (v / CELL).floor() as i32;
        let mut shown = Vec::new();
        if let Some(hollow) = self.read() {
            for z in cell(low.z)..=cell(high.z) {
                for x in cell(low.x)..=cell(high.x) {
                    let (wx, wz) = ((x as f32 + 0.5) * CELL, (z as f32 + 0.5) * CELL);
                    let to = hollow.distance(Vec3::new(wx, terrain.surface(wx, wz).0, wz));
                    shown.push((x, z, 0.5 - to / 0.14));
                }
            }
        }
        for (x, z, open) in shown {
            terrain.sand.open(x, z, open);
        }
    }

    /// Lets roofs fall in where they are too wide, too thin or too dry.
    pub fn settle(&self, terrain: &Terrain, dt: f32, sea: f32) {
        if !self.used.load(Ordering::Acquire) {
            return;
        }
        let (weak, corner) = {
            let mut hollow = self.write();
            hollow.since += dt;
            if hollow.since < 0.2 {
                return;
            }
            hollow.since = 0.0;
            hollow.turn += 1;
            let corner = hollow.blocks.get(hollow.turn % hollow.blocks.len().max(1)).map(|block| point(block.key.0 * SIDE, block.key.1 * SIDE, block.key.2 * SIDE));
            (hollow.weakest(terrain, sea), corner)
        };
        // Sand slides over the edges of an opening, or away from them.
        if let Some(corner) = corner {
            self.break_through(terrain, corner, corner + Vec3::new(1.0, 1.0, 1.0) * (SIDE as f32 * GRID));
        }
        if let Some(spot) = weak {
            self.cave_in(terrain, spot);
        }
    }

    /// The roof over a spot comes down, and the ground above sinks by as much as
    /// the hollow held.
    fn cave_in(&self, terrain: &Terrain, spot: Vec3) {
        const WIDE: f32 = 0.42;
        let mut columns = Vec::new();
        let cell = |v: f32| (v / CELL).floor() as i32;
        let (low, high, filled);
        {
            let mut hollow = self.write();
            for z in cell(spot.z - WIDE)..=cell(spot.z + WIDE) {
                for x in cell(spot.x - WIDE)..=cell(spot.x + WIDE) {
                    let (wx, wz) = ((x as f32 + 0.5) * CELL, (z as f32 + 0.5) * CELL);
                    if (wx - spot.x).hypot(wz - spot.z) > WIDE {
                        continue;
                    }
                    let top = terrain.surface(wx, wz).0;
                    let open = (0..70).filter(|step| {
                        let y = spot.y - 1.8 + *step as f32 * 0.05;
                        y < top && hollow.distance(Vec3::new(wx, y, wz)) < 0.0
                    }).count();
                    columns.push((x, z, open as f32));
                }
            }
            low = spot - Vec3::new(WIDE + FAR, 2.0, WIDE + FAR);
            high = spot + Vec3::new(WIDE + FAR, 1.7, WIDE + FAR);
            filled = hollow.change(terrain, low, high, |p, was| was.max(WIDE - (p.x - spot.x).hypot(p.z - spot.z)));
        }
        if let Some(filled) = filled {
            terrain.sand.sink(&columns, Load::of(-filled, 0.0).grains);
        }
        self.break_through(terrain, low, high);
    }

    /// Walls to draw anew, a few at a time.
    pub fn skins(&self, terrain: &Terrain, most: usize) -> Vec<Skin> {
        if !self.used.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut hollow = self.write();
        if std::mem::take(&mut hollow.reset) {
            return (0..BLOCKS).map(|slot| (slot, Vec3::ZERO, None)).collect();
        }
        let stale: Vec<usize> = (0..hollow.blocks.len()).filter(|&block| hollow.blocks[block].stale).take(most).collect();
        stale.into_iter().map(|block| {
            hollow.blocks[block].stale = false;
            let (x, y, z) = hollow.blocks[block].key;
            (block, point(x * SIDE, y * SIDE, z * SIDE), hollow.skin(terrain, block))
        }).collect()
    }

    /// Cubic metres of sand missing under the ground.
    pub fn volume(&self, terrain: &Terrain) -> f32 {
        let Some(hollow) = self.read() else { return 0.0 };
        let mut sum = 0.0;
        for block in &hollow.blocks {
            for (index, to) in block.to.iter().enumerate().filter(|(_, to)| **to < FAR) {
                let i = index as i32;
                let (x, z, y) = (i % SIDE, i / SIDE % SIDE, i / SIDE / SIDE);
                let p = point(block.key.0 * SIDE + x, block.key.1 * SIDE + y, block.key.2 * SIDE + z);
                sum += (1.0 - solid(*to)) * solid(terrain.surface(p.x, p.z).0 - p.y) * GRID.powi(3);
            }
        }
        sum
    }

    pub fn clear(&self) {
        if self.used.load(Ordering::Acquire) {
            *self.write() = Hollow { reset: true, ..Hollow::default() };
        }
    }
}

impl Hollow {
    /// The spot in the roof that is furthest past what it can bear.
    fn weakest(&self, terrain: &Terrain, sea: f32) -> Option<Vec3> {
        let mut seen = std::collections::HashSet::new();
        let mut worst: Option<(f32, Vec3)> = None;
        for block in &self.blocks {
            let (kx, _, kz) = block.key;
            if !seen.insert((kx, kz)) {
                continue;
            }
            let levels: Vec<i32> = self.blocks.iter().filter(|other| (other.key.0, other.key.2) == (kx, kz)).map(|other| other.key.1).collect();
            let (low, high) = levels.iter().fold((i32::MAX, i32::MIN), |(a, b), &y| (a.min(y), b.max(y)));
            for z in (0..SIDE).step_by(2) {
                for x in (0..SIDE).step_by(2) {
                    let (gx, gz) = (kx * SIDE + x, kz * SIDE + z);
                    // From the top down: the first hollow under solid sand.
                    let Some(roof) = (low * SIDE..(high + 1) * SIDE).rev().find(|&y| self.at(gx, y, gz) < 0.0) else { continue };
                    let p = point(gx, roof, gz);
                    let cover = terrain.surface(p.x, p.z).0 - p.y;
                    if cover < 0.02 {
                        continue;
                    }
                    let wet = terrain.sand.wetness(terrain, p.x, p.z, sea).max(deep(cover));
                    let wet = if p.y - TALL < sea { 1.0 } else { wet };
                    let holds = smoothstep(0.1, 0.4, wet) * (1.0 - smoothstep(0.8, 0.95, wet));
                    let under = p - UP * 0.15;
                    let reach = |x: f32, z: f32| {
                        (1..24).map(|step| step as f32 * 0.1).find(|&along| self.distance(under + Vec3::new(x, 0.0, z) * along) > 0.0).unwrap_or(2.4)
                    };
                    let span = [(1.0, 0.0), (0.0, 1.0), (0.7, 0.7), (0.7, -0.7)].into_iter().map(|(x, z)| reach(x, z) + reach(-x, -z)).fold(f32::MAX, f32::min);
                    let strain = span / (SPAN * holds).max(0.05) * if cover < 0.16 { 3.0 } else { 1.0 };
                    if strain > worst.map_or(1.0, |worst| worst.0) {
                        worst = Some((strain, p));
                    }
                }
            }
        }
        worst.map(|(_, spot)| spot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::sand::Surf;

    const FORWARD: Vec3 = Vec3::new(0.0, 0.0, -1.0);

    /// A beach with a steep bank of damp sand, three metres high, north of z = 0.
    fn bank() -> Terrain {
        let mut terrain = Terrain::flat(256, 64.0, 3.0);
        terrain.shore.fill([255, 0, 0, 0]);
        let mut hermite = terrain.hermite.clone();
        for (index, texel) in hermite.iter_mut().enumerate() {
            let z = (index / 256) as f32 * terrain.texel() - 32.0;
            texel[0] = 3.0 + 3.0 * smoothstep(0.0, -2.0, z);
        }
        terrain.hermite = hermite;
        terrain
    }

    fn drive(terrain: &Terrain, strokes: usize) -> (Vec3, f32) {
        let mut feet = Vec3::new(0.02, 3.0, 0.6);
        let mut out = 0.0;
        for _ in 0..strokes {
            if let Some(load) = terrain.sand.cave.bite(terrain, feet, FORWARD, 0.0) {
                out += load.volume();
            }
            while terrain.sand.cave.face(terrain, feet, FORWARD, 0.0).is_none_or(|face| face > 0.9) {
                feet = feet + FORWARD * 0.05;
            }
        }
        (feet, out)
    }

    #[test]
    fn a_tunnel_has_a_floor_a_roof_and_walls_and_all_its_sand_came_out() {
        let terrain = bank();
        assert!(terrain.sand.cave.faces_bank(&terrain, Vec3::new(0.0, 3.0, 0.4), FORWARD));
        assert!(!terrain.sand.cave.faces_bank(&terrain, Vec3::new(0.0, 3.0, 8.0), FORWARD));
        let (feet, out) = drive(&terrain, 26);
        let cave = &terrain.sand.cave;
        assert!(feet.z < -2.5, "{feet:?}");
        assert!(out > 2.0 && (cave.volume(&terrain) - out).abs() < 0.02, "{out} {}", cave.volume(&terrain));
        assert!(cave.is_inside(&terrain, feet + UP * 0.6));
        let (floor, _) = terrain.footing(feet + UP * 0.1);
        assert!((floor - 3.0).abs() < 0.08, "{floor}");
        assert!((1.1..1.5).contains(&cave.headroom(&terrain, feet, 1.8)));
        // On top of the bank nothing has changed.
        let above = Vec3::new(feet.x, terrain.surface(feet.x, feet.z).0, feet.z);
        assert!((terrain.footing(above).0 - 6.0).abs() < 0.02);
        // Walls push back, and only sideways.
        let push = cave.press(&terrain, feet + Vec3::new(0.4, 0.6, 0.0), 0.27);
        assert!(push.x < -0.1 && push.y == 0.0, "{push:?}");
        assert!(cave.press(&terrain, feet + UP * 0.6, 0.27).length() < 0.05);
        // The way in is open, the bank above the tunnel is not.
        assert!(terrain.sand.is_open(0.0, -0.6) && !terrain.sand.is_open(feet.x, feet.z));
        // It holds.
        for _ in 0..200 {
            cave.settle(&terrain, 0.1, -3.0);
        }
        assert!((cave.volume(&terrain) - out).abs() < 0.02);
    }

    #[test]
    fn looking_down_leads_under_flat_ground() {
        let terrain = bank();
        // Up on top, where the ground is level, with a first hollow to stand in.
        let mut feet = Vec3::new(0.0, 6.0, -4.0);
        terrain.sand.cave.write().change(&terrain, feet - Vec3::new(1.0, 0.5, 1.0), feet + UP, |p, was| was.min((p - feet).length() - 0.4)).unwrap();
        let mut levels = Vec::new();
        for _ in 0..40 {
            let slope = if feet.y > 4.2 { -0.5 } else { 0.0 };
            terrain.sand.cave.bite(&terrain, feet, FORWARD, slope);
            feet = feet + FORWARD * 0.2;
            feet.y = terrain.footing(feet).0;
            levels.push(feet.y);
        }
        // The last stroke downwards reaches a little ahead; from there it is level.
        assert!((3.6..4.2).contains(&feet.y), "{levels:?}");
        assert!((levels[levels.len() - 10] - feet.y).abs() < 0.03, "{levels:?}");
        assert!(terrain.sand.cave.is_inside(&terrain, feet - FORWARD * 0.4 + UP * 0.6));
        assert!(terrain.surface(feet.x, feet.z).0 > 5.95);
    }

    #[test]
    fn walls_are_covered_and_fit_their_place() {
        let terrain = bank();
        drive(&terrain, 22);
        let mut area = 0.0;
        loop {
            let skins = terrain.sand.cave.skins(&terrain, 4);
            if skins.is_empty() {
                break;
            }
            for (slot, _, walls) in skins {
                let Some(walls) = walls else { continue };
                assert!(slot < BLOCKS && walls.surfels.len() <= BLOCK_SURFELS && walls.nodes.len() <= BLOCK_SURFELS / 20, "{} {}", walls.surfels.len(), walls.nodes.len());
                area += walls.source_count as f32 * SKIN * SKIN;
            }
        }
        // Four metres around and three or four long, and the trench before it.
        assert!((12.0..50.0).contains(&area), "{area}");
    }

    #[test]
    fn a_roof_that_is_too_wide_or_too_wet_falls_in_and_the_ground_above_sinks() {
        let terrain = bank();
        let feet = Vec3::new(0.0, 3.0, -5.0);
        let hall = |half: f32| move |p: Vec3, was: f32| was.min((p.x.abs() - half).max((p.z + 6.0).abs() - 1.5).max((p.y - 3.7).abs() - 0.7));
        terrain.sand.cave.write().change(&terrain, Vec3::new(-3.0, 2.0, -9.0), Vec3::new(3.0, 5.0, -3.0), hall(1.4)).unwrap();
        let before = terrain.sand.cave.volume(&terrain);
        for _ in 0..400 {
            terrain.sand.cave.settle(&terrain, 0.1, -3.0);
            terrain.sand.update(&terrain, 0.1, &Surf { sea: -3.0, ..Surf::default() });
        }
        let after = terrain.sand.cave.volume(&terrain);
        assert!(after < 0.8 * before, "{before} {after}");
        assert!(terrain.surface(feet.x, feet.z - 1.0).0 < 5.7);
        // What fell in is what went missing on top.
        let (moved, _) = terrain.sand.balance();
        assert!((moved + before - after).abs() < 0.08 * before, "{moved} {before} {after}");
    }
}
