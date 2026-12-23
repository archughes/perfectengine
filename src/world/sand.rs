//! Sand that can be dug, heaped, wetted and washed away.
//!
//! Wherever somebody has been at work, the beach carries a second, finer grid:
//! how far the ground has moved up or down, how wet it is, and where a tunnel
//! opens. It lies on top of `Terrain::surface` as the tide pools do, here and in
//! sand.wesl, so feet and surfels agree. Tiles exist only where something has
//! changed, and heights are whole numbers, so no grain is ever lost.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use super::noise::smoothstep;
use super::renderer::Environment;
use super::terrain::{lattice_noise, shader_hash, Terrain};
use super::tunnel::Cave;

/// Metres between grid points.
pub const CELL: f32 = 1.0 / 16.0;
/// Grid points along the side of a tile, and its length in metres.
const SIDE: i32 = 64;
const TILE: f32 = SIDE as f32 * CELL;
/// Tiles kept at once; the one longest untouched makes room for a new one.
const MAX_TILES: usize = 64;
/// Metres per step of height.
const UNIT: f32 = 1.0 / 8192.0;
/// Cubic metres in one step of height on one grid cell.
const GRAIN: f32 = UNIT * CELL * CELL;
/// The deepest hole and the highest heap.
const DEEPEST: f32 = 1.9;
const HIGHEST: f32 = 2.4;
/// Words before the grid in the shader's buffer: a head, a directory of
/// 32 by 32 tiles that repeats across the world, and the range of each tile.
const DIRECTORY: usize = 8;
const RANGES: usize = DIRECTORY + 1024;
const GRID: usize = RANGES + MAX_TILES * 2;
const AREA: usize = (SIDE * SIDE) as usize;
/// Grid cells looked at in one step.
const BUSY: usize = 9000;

/// How wet is damp enough to stand, and too wet to.
pub const DAMP: f32 = 0.55;
pub const SOAKED: f32 = 1.0;

/// The steepest slope sand of this wetness holds. Dry sand rests at 34 degrees,
/// damp sand stands nearly upright, slurry runs flat.
pub fn repose(wet: f32) -> f32 {
    let stands = 0.675 + 2.3 * smoothstep(0.12, 0.4, wet);
    stands + (0.2 - stands) * smoothstep(0.77, 0.9, wet)
}

/// An amount of sand on its way somewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub grains: i64,
    pub wet: f32,
}

impl Load {
    pub fn of(volume: f32, wet: f32) -> Self {
        Self { grains: (volume / GRAIN).round() as i64, wet }
    }

    /// Cubic metres.
    pub fn volume(&self) -> f32 {
        self.grains as f32 * GRAIN
    }

    pub fn add(&mut self, other: Load) {
        let sum = self.grains + other.grains;
        if sum > 0 {
            self.wet = (self.wet * self.grains as f32 + other.wet * other.grains as f32) / sum as f32;
        }
        self.grains = sum;
    }

    /// Takes out as much as there is, up to `grains`.
    pub fn take(&mut self, grains: i64) -> Load {
        let part = grains.clamp(0, self.grains);
        self.grains -= part;
        Load { grains: part, wet: self.wet }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cell {
    /// How far the ground has moved, in steps of [`UNIT`].
    moved: i16,
    wet: u8,
    /// Above one half there is no ground here: a tunnel comes out.
    open: u8,
}

struct Tile {
    key: (i32, i32),
    cells: Vec<Cell>,
    /// The ground as nature left it; NaN where nobody has asked yet.
    base: Vec<f32>,
    /// Waiting in `restless`.
    queued: Vec<bool>,
    dirty: bool,
    used: u64,
}

#[derive(Default)]
struct Grid {
    tiles: Vec<Tile>,
    index: HashMap<(i32, i32), usize>,
    /// Cells that may have to slide.
    restless: Vec<(i32, i32)>,
    clock: u64,
    /// Time owed to sliding, draining, drying and the waves.
    slide: f32,
    drain: f32,
    dry: f32,
    wash: f32,
    /// Everything has to be sent to the shaders again.
    reset: bool,
    /// Grains the sea has carried off, less what it brought.
    washed: i64,
}

/// The sand of one world. Reading is free while nobody has dug anything.
#[derive(Default)]
pub struct Sand {
    used: AtomicBool,
    grid: RwLock<Grid>,
    /// What has been hollowed out below.
    pub cave: Cave,
}

/// What the sea is doing, for sand within its reach.
#[derive(Clone, Copy, Debug, Default)]
pub struct Surf {
    pub sea: f32,
    pub time: f32,
    pub wind: f32,
    pub wind_heading: f32,
}

impl Surf {
    pub fn of(environment: &Environment) -> Self {
        let Environment { time, wind, wind_heading, .. } = *environment;
        Self { sea: environment.sea_level(), time, wind, wind_heading }
    }
}

fn split(x: i32, z: i32) -> ((i32, i32), usize) {
    let key = (x.div_euclid(SIDE), z.div_euclid(SIDE));
    (key, (z.rem_euclid(SIDE) * SIDE + x.rem_euclid(SIDE)) as usize)
}

/// Middle of a grid cell in the world.
fn middle(cell: i32) -> f32 {
    (cell as f32 + 0.5) * CELL
}

fn cell_of(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

/// Quadratic B-spline weights around the nearest cell, and their slopes.
fn weights(t: f32) -> ([f32; 3], [f32; 3]) {
    let (a, b) = (0.5 - t, 0.5 + t);
    ([0.5 * a * a, 0.75 - t * t, 0.5 * b * b], [-a, -2.0 * t, b])
}

impl Grid {
    fn cell(&self, x: i32, z: i32) -> Cell {
        let (key, at) = split(x, z);
        self.index.get(&key).map_or(Cell::default(), |&tile| self.tiles[tile].cells[at])
    }

    /// `(moved, d/dx, d/dz, wetness, open)` at a point.
    fn sample(&self, x: f32, z: f32) -> [f32; 5] {
        let (px, pz) = (x / CELL - 0.5, z / CELL - 0.5);
        let (cx, cz) = ((px + 0.5).floor(), (pz + 0.5).floor());
        let ((wx, dx), (wz, dz)) = (weights(px - cx), weights(pz - cz));
        let mut out = [0.0; 5];
        for j in 0..3 {
            for i in 0..3 {
                let cell = self.cell(cx as i32 + i as i32 - 1, cz as i32 + j as i32 - 1);
                if cell == Cell::default() {
                    continue;
                }
                let moved = cell.moved as f32 * UNIT;
                let weight = wx[i] * wz[j];
                out[0] += weight * moved;
                out[1] += dx[i] * wz[j] * moved / CELL;
                out[2] += wx[i] * dz[j] * moved / CELL;
                out[3] += weight * cell.wet as f32 / 255.0;
                out[4] += weight * cell.open as f32 / 255.0;
            }
        }
        out
    }

    /// The tile a cell is in, made if need be. A tile never borders on nothing:
    /// see `touch`.
    fn tile(&mut self, key: (i32, i32)) -> usize {
        if let Some(&tile) = self.index.get(&key) {
            return tile;
        }
        // The directory repeats: two tiles in the same place of it cannot both stay.
        let rival = self.tiles.iter().position(|tile| {
            (tile.key.0 - key.0).rem_euclid(32) == 0 && (tile.key.1 - key.1).rem_euclid(32) == 0
        });
        let place = rival.or_else(|| {
            (self.tiles.len() == MAX_TILES).then(|| (0..MAX_TILES).min_by_key(|&tile| self.tiles[tile].used).unwrap_or(0))
        });
        let fresh = Tile {
            key,
            cells: vec![Cell::default(); AREA],
            base: vec![f32::NAN; AREA],
            queued: vec![false; AREA],
            dirty: true,
            used: self.clock,
        };
        let tile = match place {
            Some(tile) => {
                self.index.remove(&self.tiles[tile].key);
                self.tiles[tile] = fresh;
                self.restless.retain(|&(x, z)| self.index.contains_key(&split(x, z).0));
                tile
            }
            None => {
                self.tiles.push(fresh);
                self.tiles.len() - 1
            }
        };
        self.index.insert(key, tile);
        tile
    }

    fn edit(&mut self, x: i32, z: i32, change: impl FnOnce(&mut Cell)) {
        let (key, at) = split(x, z);
        // Its neighbours blend it in, so their tiles have to exist as well.
        let (lx, lz) = (x.rem_euclid(SIDE), z.rem_euclid(SIDE));
        if lx < 2 || lz < 2 || lx >= SIDE - 2 || lz >= SIDE - 2 {
            for near in [split(x - 2, z - 2).0, split(x + 2, z - 2).0, split(x - 2, z + 2).0, split(x + 2, z + 2).0] {
                self.tile(near);
            }
        }
        let clock = self.clock;
        let tile = self.tile(key);
        let tile = &mut self.tiles[tile];
        change(&mut tile.cells[at]);
        (tile.dirty, tile.used) = (true, clock);
    }

    /// Height of the ground in a cell as it is now.
    fn height(&mut self, terrain: &Terrain, x: i32, z: i32) -> f32 {
        self.base(terrain, x, z) + self.cell(x, z).moved as f32 * UNIT
    }

    fn base(&mut self, terrain: &Terrain, x: i32, z: i32) -> f32 {
        let (key, at) = split(x, z);
        let Some(&tile) = self.index.get(&key) else {
            return terrain.bare(middle(x), middle(z), CELL).0;
        };
        let base = &mut self.tiles[tile].base[at];
        if base.is_nan() {
            *base = terrain.bare(middle(x), middle(z), CELL).0;
        }
        *base
    }

    fn wake(&mut self, x: i32, z: i32) {
        let (key, at) = split(x, z);
        let Some(&tile) = self.index.get(&key) else { return };
        if !std::mem::replace(&mut self.tiles[tile].queued[at], true) {
            self.restless.push((x, z));
        }
    }

    fn wake_around(&mut self, x: i32, z: i32) {
        for dz in -1..=1 {
            for dx in -1..=1 {
                self.wake(x + dx, z + dz);
            }
        }
    }

    /// Every cell that is not as nature made it.
    fn altered(&self) -> Vec<(i32, i32, Cell)> {
        self.tiles.iter().flat_map(|tile| {
            tile.cells.iter().enumerate().filter(|(_, cell)| **cell != Cell::default()).map(|(at, cell)| {
                let at = at as i32;
                (tile.key.0 * SIDE + at % SIDE, tile.key.1 * SIDE + at / SIDE, *cell)
            })
        }).collect()
    }

    /// One step of sliding: every restless cell sheds what it cannot hold to the
    /// neighbour that lies lowest for its distance.
    fn slump(&mut self, terrain: &Terrain, sea: f32) {
        let mut list = std::mem::take(&mut self.restless);
        if list.len() > BUSY {
            self.restless = list.split_off(BUSY);
        }
        for &(x, z) in &list {
            let (key, at) = split(x, z);
            if let Some(&tile) = self.index.get(&key) {
                self.tiles[tile].queued[at] = false;
            }
        }
        for (x, z) in list {
            let here = self.cell(x, z);
            if here.open > 127 {
                continue;
            }
            let base = self.base(terrain, x, z);
            let height = base + here.moved as f32 * UNIT;
            let wet = (here.wet as f32 / 255.0).max(soak(height, sea));
            let hold = repose(wet);
            let mut worst = (0.0f32, 0, 0);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    if (dx, dz) == (0, 0) || self.cell(x + dx, z + dz).open > 127 {
                        continue;
                    }
                    let run = CELL * ((dx * dx + dz * dz) as f32).sqrt();
                    let natural = base - self.base(terrain, x + dx, z + dz);
                    // What nature has piled up stays, however steep.
                    let excess = height - self.height(terrain, x + dx, z + dz) - (hold * run).max(natural);
                    if excess / run > worst.0 {
                        worst = (excess / run, dx, dz);
                    }
                }
            }
            let (steep, dx, dz) = worst;
            let run = CELL * ((dx * dx + dz * dz) as f32).sqrt();
            let slide = (steep * run * 0.4 / UNIT) as i32;
            if slide < 3 {
                continue;
            }
            let there = self.cell(x + dx, z + dz);
            let lowest = (-DEEPEST / UNIT) as i32;
            let slide = slide.min(here.moved as i32 - lowest).min((HIGHEST / UNIT) as i32 - there.moved as i32);
            if slide <= 0 {
                continue;
            }
            self.edit(x, z, |cell| cell.moved -= slide as i16);
            let share = (slide as f32 * UNIT / 0.008).min(1.0);
            self.edit(x + dx, z + dz, |cell| {
                cell.moved += slide as i16;
                cell.wet = (cell.wet as f32 + (here.wet as f32 - cell.wet as f32) * share) as u8;
            });
            self.wake_around(x, z);
            self.wake_around(x + dx, z + dz);
        }
    }
}

/// How wet sand is just from lying near the level of the sea.
fn soak(height: f32, sea: f32) -> f32 {
    if height < sea + 0.01 { SOAKED } else { 0.7 * smoothstep(sea + 0.5, sea + 0.2, height) }
}

/// Dampness of sand this far below the old surface, dug up for the first time.
pub fn deep(depth: f32) -> f32 {
    DAMP * smoothstep(0.06, 0.34, depth)
}

impl Sand {
    fn read(&self) -> Option<RwLockReadGuard<'_, Grid>> {
        self.used.load(Ordering::Acquire).then(|| self.grid.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn write(&self) -> RwLockWriteGuard<'_, Grid> {
        self.used.store(true, Ordering::Release);
        self.grid.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// A terrain sample `(height, dh/dx, dh/dz)` with what has been dug and
    /// heaped; `moved_ground` in sand.wesl.
    pub fn moved(&self, x: f32, z: f32, surface: (f32, f32, f32)) -> (f32, f32, f32) {
        let Some(grid) = self.read() else { return surface };
        let [h, gx, gz, ..] = grid.sample(x, z);
        (surface.0 + h, surface.1 + gx, surface.2 + gz)
    }

    /// The same, sloping as a foot feels it rather than from grain to grain.
    pub fn broadly_moved(&self, x: f32, z: f32, surface: (f32, f32, f32)) -> (f32, f32, f32) {
        let Some(grid) = self.read() else { return surface };
        const FOOT: f32 = 0.22;
        let at = |dx: f32, dz: f32| grid.sample(x + dx, z + dz)[0];
        let slope = |a: f32, b: f32| (a - b) / (2.0 * FOOT);
        (
            surface.0 + at(0.0, 0.0),
            surface.1 + slope(at(FOOT, 0.0), at(-FOOT, 0.0)),
            surface.2 + slope(at(0.0, FOOT), at(0.0, -FOOT)),
        )
    }

    /// How far the ground has moved here, in metres.
    pub fn offset(&self, x: f32, z: f32) -> f32 {
        self.read().map_or(0.0, |grid| grid.sample(x, z)[0])
    }

    /// Is the ground gone here, because a tunnel comes out?
    pub fn is_open(&self, x: f32, z: f32) -> bool {
        self.read().is_some_and(|grid| grid.sample(x, z)[4] > 0.5)
    }

    /// 0 dry, about [`DAMP`] damp, 1 slurry.
    pub fn wetness(&self, terrain: &Terrain, x: f32, z: f32, sea: f32) -> f32 {
        let wet = self.read().map_or(0.0, |grid| grid.sample(x, z)[3]);
        wet.max(soak(terrain.surface(x, z).0, sea))
    }

    /// Takes a scoop out of the ground around a point.
    pub fn dig(&self, terrain: &Terrain, x: f32, z: f32, radius: f32, depth: f32) -> Load {
        let mut grid = self.write();
        grid.clock += 1;
        let mut load = Load::default();
        for (cx, cz, near) in disc(x, z, radius) {
            if !diggable(terrain, middle(cx), middle(cz)) {
                continue;
            }
            let was = grid.cell(cx, cz);
            // Flat in the middle, round at the rim: the print of a blade.
            let cut = (depth * smoothstep(0.0, 0.75, near) / UNIT) as i32;
            let cut = cut.min(was.moved as i32 + (DEEPEST / UNIT) as i32).max(0);
            if cut == 0 {
                continue;
            }
            let below = (cut - was.moved as i32) as f32 * UNIT;
            let wet = (was.wet as f32 / 255.0).max(deep(below));
            load.add(Load { grains: cut as i64, wet: 0.5 * (wet + was.wet as f32 / 255.0) });
            grid.edit(cx, cz, |cell| {
                cell.moved -= cut as i16;
                cell.wet = (wet * 255.0) as u8;
            });
            grid.wake_around(cx, cz);
        }
        load
    }

    /// Drops a load as a heap. Returns what did not fit.
    pub fn heap(&self, x: f32, z: f32, radius: f32, mut load: Load) -> Load {
        let mut grid = self.write();
        grid.clock += 1;
        let cells: Vec<_> = disc(x, z, radius).collect();
        let total: f32 = cells.iter().map(|cell| cell.2).sum();
        let grains = load.grains;
        for (turn, &(cx, cz, near)) in cells.iter().enumerate() {
            let last = turn + 1 == cells.len();
            let share = if last { load.grains } else { (grains as f32 * near / total) as i64 };
            let was = grid.cell(cx, cz);
            let part = load.take(share.min((HIGHEST / UNIT) as i64 - was.moved as i64));
            if part.grains == 0 {
                continue;
            }
            let cover = (part.grains as f32 * UNIT / 0.03).min(1.0);
            grid.edit(cx, cz, |cell| {
                cell.moved += part.grains as i16;
                cell.wet = (cell.wet as f32 + (load.wet * 255.0 - cell.wet as f32) * cover) as u8;
            });
            grid.wake_around(cx, cz);
        }
        load
    }

    /// Water soaks into the ground. `amount` 1 turns the middle to slurry.
    pub fn pour(&self, terrain: &Terrain, x: f32, z: f32, radius: f32, amount: f32) {
        let mut grid = self.write();
        grid.clock += 1;
        for (cx, cz, near) in disc(x, z, radius) {
            if !diggable(terrain, middle(cx), middle(cz)) {
                continue;
            }
            let more = amount * smoothstep(0.0, 0.6, near) * 255.0;
            if more >= 1.0 {
                grid.edit(cx, cz, |cell| cell.wet = (cell.wet as f32 + more).min(255.0) as u8);
                grid.wake_around(cx, cz);
            }
        }
    }

    /// Smooths and firms what lies under the flat of the spade.
    pub fn pat(&self, x: f32, z: f32, radius: f32) {
        let mut grid = self.write();
        grid.clock += 1;
        let cells: Vec<_> = disc(x, z, radius).collect();
        for &(cx, cz, _) in &cells {
            // Sand goes from the higher of each pair to the lower.
            for (dx, dz) in [(1, 0), (0, 1)] {
                let (a, b) = (grid.cell(cx, cz), grid.cell(cx + dx, cz + dz));
                let half = (a.moved as i32 - b.moved as i32) / 4;
                if half != 0 {
                    grid.edit(cx, cz, |cell| cell.moved -= half as i16);
                    grid.edit(cx + dx, cz + dz, |cell| cell.moved += half as i16);
                }
            }
            grid.wake_around(cx, cz);
        }
    }

    /// Opens or closes the ground above a tunnel; `shown` is 1 where nothing
    /// is left of it.
    pub fn open(&self, x: i32, z: i32, shown: f32) {
        let mut grid = self.write();
        let open = (shown.clamp(0.0, 1.0) * 255.0) as u8;
        if grid.cell(x, z).open != open {
            grid.edit(x, z, |cell| cell.open = open);
            grid.wake_around(x, z);
        }
    }

    /// Lowers columns of ground by shares of so many grains, because something
    /// below them has given way.
    pub fn sink(&self, columns: &[(i32, i32, f32)], grains: i64) {
        let total: f32 = columns.iter().map(|column| column.2).sum();
        if total <= 0.0 || grains <= 0 {
            return;
        }
        let mut grid = self.write();
        grid.clock += 1;
        let mut left = grains;
        for (turn, &(x, z, share)) in columns.iter().enumerate() {
            let part = if turn + 1 == columns.len() { left } else { (grains as f32 * share / total) as i64 };
            let part = part.min(left).clamp(0, 16_000);
            left -= part;
            let depth = part as f32 * UNIT;
            grid.edit(x, z, |cell| {
                cell.moved = cell.moved.saturating_sub(part as i16);
                cell.wet = cell.wet.max((deep(depth) * 255.0) as u8);
            });
            grid.wake_around(x, z);
        }
    }

    /// Cubic metres heaped up less those dug out, and those the sea took.
    pub fn balance(&self) -> (f32, f32) {
        self.read().map_or((0.0, 0.0), |grid| {
            let sum: i64 = grid.altered().iter().map(|(.., cell)| cell.moved as i64).sum();
            (sum as f32 * GRAIN, grid.washed as f32 * GRAIN)
        })
    }

    /// Nothing is sliding any more.
    pub fn is_still(&self) -> bool {
        self.read().is_none_or(|grid| grid.restless.is_empty())
    }

    /// Puts everything back as it was.
    pub fn clear(&self) {
        self.cave.clear();
        if self.used.load(Ordering::Acquire) {
            let mut grid = self.write();
            *grid = Grid { reset: true, ..Grid::default() };
        }
    }

    /// Sliding, draining, drying, and the waves at work.
    pub fn update(&self, terrain: &Terrain, dt: f32, surf: &Surf) {
        if !self.used.load(Ordering::Acquire) {
            return;
        }
        let mut grid = self.write();
        if grid.tiles.is_empty() {
            return;
        }
        const STEP: f32 = 1.0 / 40.0;
        grid.slide = (grid.slide + dt).min(4.0 * STEP);
        while grid.slide >= STEP {
            grid.slide -= STEP;
            if !grid.restless.is_empty() {
                grid.slump(terrain, surf.sea);
            }
        }
        // Slurry drains to merely damp within seconds; the rest takes minutes.
        grid.drain += dt;
        if grid.drain > 0.2 {
            grid.drain = 0.0;
            grid.fade(|cell| cell.wet > 184);
        }
        grid.dry += dt;
        if grid.dry > 2.4 {
            grid.dry = 0.0;
            grid.fade(|cell| cell.wet as f32 > 200.0 * deep(-cell.moved as f32 * UNIT));
        }
        grid.wash += dt;
        if grid.wash > 0.1 {
            let dt = std::mem::take(&mut grid.wash);
            grid.lap(terrain, dt, surf);
        }
    }

    /// Words of the shaders' buffer that have changed, with where they go.
    pub fn changes(&self) -> Vec<(u32, Vec<u32>)> {
        if !self.used.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut grid = self.write();
        let reset = std::mem::take(&mut grid.reset);
        if !reset && grid.tiles.iter().all(|tile| !tile.dirty) {
            return Vec::new();
        }
        let mut out = vec![(0, grid.head())];
        for (slot, tile) in grid.tiles.iter_mut().enumerate() {
            if std::mem::take(&mut tile.dirty) || reset {
                out.push(((GRID + slot * AREA) as u32, tile.words()));
            }
        }
        out
    }

    /// The whole buffer.
    pub fn image(&self) -> Vec<u32> {
        let mut out = vec![0; GRID + MAX_TILES * AREA];
        if let Some(grid) = self.read() {
            out[..GRID].copy_from_slice(&grid.head());
            for (slot, tile) in grid.tiles.iter().enumerate() {
                out[GRID + slot * AREA..][..AREA].copy_from_slice(&tile.words());
            }
        }
        out
    }
}

impl Tile {
    fn words(&self) -> Vec<u32> {
        self.cells.iter().map(|cell| cell.moved as u16 as u32 | (cell.wet as u32) << 16 | (cell.open as u32) << 24).collect()
    }
}

impl Grid {
    /// Takes one step of wetness off the cells that `dries` picks.
    fn fade(&mut self, dries: impl Fn(&Cell) -> bool) {
        let mut woken = Vec::new();
        for tile in &mut self.tiles {
            for at in 0..AREA {
                let cell = &mut tile.cells[at];
                if cell.wet > 0 && dries(cell) {
                    cell.wet -= 1;
                    tile.dirty = true;
                    // Slopes only care now and then.
                    if cell.wet % 8 == 0 && cell.moved != 0 {
                        woken.push((tile.key.0 * SIDE + at as i32 % SIDE, tile.key.1 * SIDE + at as i32 / SIDE));
                    }
                }
            }
        }
        for (x, z) in woken {
            self.wake(x, z);
        }
    }

    /// Waves wet what they reach, carry off heaps and fill holes in, the lowest
    /// ground first.
    fn lap(&mut self, terrain: &Terrain, dt: f32, surf: &Surf) {
        for (x, z, cell) in self.altered() {
            let height = self.height(terrain, x, z);
            if height > surf.sea + 1.6 {
                continue;
            }
            let level = waterline(terrain, middle(x), middle(z), surf);
            if level < height {
                continue;
            }
            let wet = cell.wet.max(236);
            // Deep, still water does little; a thin rushing sheet a lot.
            let force = 0.35 + 0.65 * smoothstep(0.6, 0.02, surf.sea - height);
            let moved = cell.moved as f32 * (-0.16 * force * dt).exp();
            let moved = (moved.abs() as i16) * cell.moved.signum();
            if moved != cell.moved || wet != cell.wet {
                self.washed += (cell.moved - moved) as i64;
                self.edit(x, z, |cell| (cell.moved, cell.wet) = (moved, wet));
                self.wake_around(x, z);
            }
        }
    }

    /// Head, directory and ranges for the shaders.
    fn head(&self) -> Vec<u32> {
        let mut out = vec![0; GRID];
        let (mut low, mut high) = ([i32::MAX; 2], [i32::MIN; 2]);
        let mut whole = [0.0f32; 2];
        for (slot, tile) in self.tiles.iter().enumerate() {
            let (x, z) = tile.key;
            (low, high) = ([low[0].min(x), low[1].min(z)], [high[0].max(x), high[1].max(z)]);
            let mut range = [0i16; 2];
            for cell in &tile.cells {
                range = [range[0].min(cell.moved), range[1].max(cell.moved)];
            }
            // Next door reaches in by a cell or two.
            for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let Some(&next) = self.index.get(&(x + dx, z + dz)) else { continue };
                let span = |d: i32| match d { 1 => 0..2, -1 => SIDE - 2..SIDE, _ => 0..SIDE };
                for cz in span(dz) {
                    for cx in span(dx) {
                        let moved = self.tiles[next].cells[(cz * SIDE + cx) as usize].moved;
                        range = [range[0].min(moved), range[1].max(moved)];
                    }
                }
            }
            let range = range.map(|v| v as f32 * UNIT);
            whole = [whole[0].min(range[0]), whole[1].max(range[1])];
            out[RANGES + slot * 2] = range[0].to_bits();
            out[RANGES + slot * 2 + 1] = range[1].to_bits();
            let place = (z.rem_euclid(32) * 32 + x.rem_euclid(32)) as usize;
            out[DIRECTORY + place] = (slot as u32 + 1) | (x as u32 & 0xfff) << 8 | (z as u32 & 0xfff) << 20;
        }
        out[0] = self.tiles.len() as u32;
        for axis in 0..2 {
            out[1 + axis] = (low[axis] as f32 * TILE).to_bits();
            out[3 + axis] = ((high[axis].saturating_add(1)) as f32 * TILE).to_bits();
        }
        out[5] = whole[0].to_bits();
        out[6] = whole[1].to_bits();
        out
    }
}

/// Cells within `radius` of a point, each with 1 in the middle to 0 at the rim.
fn disc(x: f32, z: f32, radius: f32) -> impl Iterator<Item = (i32, i32, f32)> {
    let (x0, x1) = (cell_of(x - radius), cell_of(x + radius));
    let (z0, z1) = (cell_of(z - radius), cell_of(z + radius));
    (z0..=z1).flat_map(move |cz| (x0..=x1).map(move |cx| (cx, cz))).filter_map(move |(cx, cz)| {
        let d = (middle(cx) - x).hypot(middle(cz) - z) / radius;
        (d < 1.0).then_some((cx, cz, 1.0 - d * d))
    })
}

/// Only sand can be dug: not rock, not turf, not the bed of a tide pool.
pub fn diggable(terrain: &Terrain, x: f32, z: f32) -> bool {
    let (height, ..) = terrain.sample_untouched(x, z);
    let [sand, _, crag, _] = terrain.zones(x, z, height);
    sand > 0.45 && crag < 0.25 && terrain.pools.iter().all(|pool| (x - pool.x).hypot(z - pool.z) > pool.radius + 3.0)
}

/// Height of the water over a spot on the beach at this moment: the part of
/// `open_sheet` in scene.wesl that matters where it is shallow.
pub fn waterline(terrain: &Terrain, x: f32, z: f32, surf: &Surf) -> f32 {
    let (base, gx, gz) = terrain.sample_untouched(x, z);
    let depth = surf.sea - base;
    if !(-1.5..7.0).contains(&depth) {
        return surf.sea;
    }
    let near = 1.0 - smoothstep(5.0, 7.0, depth);
    let slope = gx.hypot(gz).max(1.0e-3);
    let (sin, cos) = surf.wind_heading.sin_cos();
    let exposure = 0.3 + 0.7 * smoothstep(-0.6, 0.7, (gx * cos + gz * sin) / slope);
    let turns = surf.time / 7.5 + depth.max(0.0).sqrt() * 0.9 + 0.5 * lattice_noise(x * 0.013, z * 0.013, 170).0;
    let number = turns.floor();
    let phase = turns - number - 0.5;
    let own = (shader_hash((number as i32 as u32).wrapping_add(77)) >> 8) as f32 / 16_777_216.0;
    let force = exposure * (0.2 + 0.95 * surf.wind) * (0.45 + 0.85 * own * own) * (0.16 / slope + 0.25).min(1.0);
    let wanted = 1.1 * force * (1.0 - smoothstep(2.4, 6.0, depth)) + 0.05 * force;
    let height = wanted.min(0.72 * depth.max(0.0) + 0.07) * near;
    let front = (-phase * phase * if phase < 0.0 { 210.0 } else { 38.0 }).exp();
    let swash = 0.5 + 0.5 * (TAU * (phase + 0.08)).cos();
    surf.sea + height * (front - 0.22) + near * force * 0.3 * swash * (1.0 - smoothstep(0.0, 0.7, depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat beach, all of it sand.
    fn beach() -> Terrain {
        let mut terrain = Terrain::flat(64, 128.0, 3.0);
        terrain.shore.fill([255, 0, 0, 0]);
        terrain
    }

    const FAR: Surf = Surf { sea: -5.0, time: 0.0, wind: 0.5, wind_heading: 0.0 };

    fn settle(terrain: &Terrain, seconds: f32, surf: &Surf) {
        for _ in 0..(seconds * 60.0) as usize {
            terrain.sand.update(terrain, 1.0 / 60.0, surf);
        }
    }

    /// The steepest slope along a line, measured over a hand's breadth.
    fn steepest(terrain: &Terrain, z: f32, from: f32, to: f32) -> f32 {
        let height = |x: f32| terrain.surface(x, z).0;
        let steps = ((to - from) / 0.02) as usize;
        (0..steps).map(|i| from + i as f32 * 0.02).map(|x| (height(x + 0.13) - height(x)).abs() / 0.13).fold(0.0, f32::max)
    }

    #[test]
    fn sand_only_moves_from_one_place_to_another() {
        let terrain = beach();
        let mut bucket = Load::default();
        for i in 0..6 {
            bucket.add(terrain.sand.dig(&terrain, 1.0 + 0.1 * i as f32, 2.0, 0.24, 0.11));
        }
        let dug = bucket.volume();
        assert!(dug > 0.03, "{dug}");
        assert!((terrain.sand.balance().0 + dug).abs() < 1.0e-6);
        let part = bucket.take(bucket.grains / 3);
        assert_eq!(terrain.sand.heap(2.6, 2.0, 0.2, part).grains, 0);
        terrain.sand.pat(2.6, 2.0, 0.3);
        settle(&terrain, 6.0, &FAR);
        assert!((terrain.sand.balance().0 + bucket.volume()).abs() < 1.0e-6, "{:?}", terrain.sand.balance());
        assert_eq!(terrain.sand.balance().1, 0.0);
    }

    #[test]
    fn heaps_settle_to_the_slope_their_wetness_holds() {
        let slope = |wet: f32| {
            let terrain = beach();
            terrain.sand.heap(0.0, 0.0, 0.3, Load::of(0.12, wet));
            settle(&terrain, 5.0, &FAR);
            assert!(terrain.sand.is_still() || wet > 0.8);
            steepest(&terrain, 0.0, 0.0, 1.5)
        };
        let (dry, damp, soaked) = (slope(0.0), slope(DAMP), slope(SOAKED));
        println!("dry {dry}, damp {damp}, soaked {soaked}");
        assert!((0.5..0.75).contains(&dry), "{dry}");
        assert!(damp > 2.0 * dry, "{damp}");
        assert!(soaked < 0.6 * dry, "{soaked}");
    }

    #[test]
    fn a_heap_slides_down_when_water_is_poured_on_it_and_stands_again_as_it_drains() {
        let terrain = beach();
        terrain.sand.heap(0.0, 0.0, 0.3, Load::of(0.08, DAMP));
        settle(&terrain, 1.0, &FAR);
        let before = terrain.surface(0.0, 0.0).0;
        terrain.sand.pour(&terrain, 0.0, 0.0, 0.5, 1.0);
        settle(&terrain, 2.0, &FAR);
        assert!(terrain.surface(0.0, 0.0).0 < before - 0.05);
        settle(&terrain, 16.0, &FAR);
        let wet = terrain.sand.wetness(&terrain, 0.0, 0.0, FAR.sea);
        assert!((0.5..0.76).contains(&wet), "{wet}");
        settle(&terrain, 420.0, &FAR);
        assert!(terrain.sand.wetness(&terrain, 0.0, 0.0, FAR.sea) < 0.05);
    }

    #[test]
    fn nothing_changes_outside_the_tiles_and_restoring_forgets_everything() {
        let terrain = beach();
        // On the corner of four tiles.
        for _ in 0..12 {
            terrain.sand.dig(&terrain, 0.0, 0.0, 0.3, 0.1);
        }
        settle(&terrain, 3.0, &FAR);
        for (x, z) in [(3.0, 0.0), (0.0, -3.0), (40.0, 40.0), (-128.0, 0.0)] {
            assert_eq!(terrain.sand.offset(x, z), 0.0);
            assert_eq!(terrain.surface(x, z).0, terrain.bare(x, z, 0.0).0);
        }
        let grid = terrain.sand.read().unwrap();
        for (x, z, _) in grid.altered() {
            for (dx, dz) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
                assert!(grid.index.contains_key(&split(x + dx, z + dz).0));
            }
        }
        let head = grid.head();
        assert!(grid.tiles.len() == 4 && head[0] == 4);
        // Its range holds everything that is drawn in a tile.
        for slot in 0..4 {
            let low = f32::from_bits(head[RANGES + slot * 2]);
            assert!(low < -0.25, "{low}");
        }
        drop(grid);
        terrain.sand.clear();
        assert_eq!(terrain.sand.offset(0.0, 0.0), 0.0);
        assert_eq!(terrain.sand.changes()[0].1[0], 0);
    }

    #[test]
    fn only_as_many_tiles_are_kept_as_there_is_room_for() {
        let terrain = Terrain::flat(256, 1024.0, 3.0);
        let terrain = { let mut terrain = terrain; terrain.shore.fill([255, 0, 0, 0]); terrain };
        for i in 0..90 {
            terrain.sand.dig(&terrain, -480.0 + 10.6 * i as f32, 2.0, 0.24, 0.1);
        }
        let grid = terrain.sand.read().unwrap();
        assert!(grid.tiles.len() <= MAX_TILES && grid.index.len() == grid.tiles.len());
        for (key, &tile) in &grid.index {
            assert_eq!(grid.tiles[tile].key, *key);
        }
    }

    #[test]
    fn rock_and_turf_cannot_be_dug() {
        let terrain = Terrain::flat(64, 128.0, 3.0);
        assert!(!diggable(&terrain, 0.0, 0.0));
        assert_eq!(terrain.sand.dig(&terrain, 0.0, 0.0, 0.3, 0.1).grains, 0);
        assert_eq!(terrain.sand.offset(0.0, 0.0), 0.0);
    }

    #[test]
    fn the_sea_takes_back_what_it_reaches_and_nothing_else() {
        let terrain = beach();
        terrain.sand.heap(0.0, 0.0, 0.3, Load::of(0.08, DAMP));
        terrain.sand.dig(&terrain, 3.0, 0.0, 0.3, 0.1);
        settle(&terrain, 30.0, &Surf { sea: 1.2, time: 0.0, wind: 0.5, wind_heading: 0.0 });
        assert!(terrain.surface(0.0, 0.0).0 > 3.2);
        settle(&terrain, 90.0, &Surf { sea: 3.3, time: 0.0, wind: 0.5, wind_heading: 0.0 });
        let (left, washed) = terrain.sand.balance();
        assert!((terrain.surface(0.0, 0.0).0 - 3.0).abs() < 0.02 && (terrain.surface(3.0, 0.0).0 - 3.0).abs() < 0.02);
        assert!((left + washed - 0.08).abs() < 0.03, "{left} {washed}");
    }
}
