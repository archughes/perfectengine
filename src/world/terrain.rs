//! Island heightfield: domain-warped ridged noise shaped by droplet erosion.
//!
//! The grid is only the low-frequency skeleton of the terrain. The GPU
//! reconstructs a C1 bicubic Hermite surface from it, adds noise octaves down to
//! the size of a pixel, and generates surfels on demand from an implicit
//! quadtree, so ground detail costs no memory at any distance.

use crate::geometry::implicit::Vec3;
use super::noise::{fbm2, ridged2, smoothstep, Rng};
use super::parallel_map;
use super::sand::Sand;
use super::shore::{self, Slope, Zones, SHORE_HIGH, SHORE_LOW};
use super::tidepool::{self, Pool};

pub struct Terrain {
    /// Texels per side.
    pub resolution: usize,
    /// World edge length in metres; the island is centred on the origin.
    pub size: f32,
    pub heights: Vec<f32>,
    /// `[h, dh/du, dh/dv, d2h/dudv]` per texel, derivatives in texel units.
    pub hermite: Vec<[f32; 4]>,
    /// `[wetness, sky visibility, forest density, grass density]`.
    pub maps: Vec<[u8; 4]>,
    /// `[sand, dunes, crags, sea]`: what the coast is made of, see `shore.rs`.
    pub shore: Zones,
    /// (min, max) mip chain; level k has cells spanning 2^k texels.
    pub bounds: Vec<[f32; 2]>,
    /// Offset of each mip level inside `bounds`.
    pub bound_levels: Vec<u32>,
    /// Basins cut into the surface; see tidepool.rs.
    pub pools: Vec<Pool>,
    /// What has been dug and heaped since; see sand.rs.
    pub sand: Sand,
}

/// `hash_u32` from common.wesl.
pub fn shader_hash(value: u32) -> u32 {
    let h = value.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let h = ((h >> ((h >> 28) + 4)) ^ h).wrapping_mul(277_803_737);
    (h >> 22) ^ h
}

/// `noise2` from common.wesl, bit for bit: value in [-1, 1] and its gradient.
pub fn lattice_noise(x: f32, z: f32, salt: u32) -> (f32, f32, f32) {
    use shader_hash as hash;
    let (x0, z0) = (x.floor(), z.floor());
    let corner = |dx: i32, dz: i32| {
        let (cx, cz) = ((x0 as i32 + dx) as u32, (z0 as i32 + dz) as u32);
        (hash(cx ^ hash(cz ^ hash(salt))) >> 8) as f32 / 16_777_216.0
    };
    let smooth = |f: f32| (f * f * f * (f * (f * 6.0 - 15.0) + 10.0), 30.0 * f * f * (f * (f - 2.0) + 1.0));
    let ((u, du), (v, dv)) = (smooth(x - x0), smooth(z - z0));
    let (a, b, c, d) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
    let k = a - b - c + d;
    (
        (a + (b - a) * u + (c - a) * v + k * u * v) * 2.0 - 1.0,
        du * (b - a + k * v) * 2.0,
        dv * (c - a + k * u) * 2.0,
    )
}

impl Terrain {
    pub fn generate(seed: u64, resolution: usize, size: f32) -> Self {
        assert!(resolution.is_power_of_two(), "terrain resolution must be a power of two");
        let mut terrain = Self {
            resolution,
            size,
            heights: raw_heights(seed as u32, resolution, size),
            hermite: Vec::new(),
            maps: Vec::new(),
            shore: vec![[0; 4]; resolution * resolution],
            bounds: Vec::new(),
            bound_levels: Vec::new(),
            pools: Vec::new(),
            sand: Sand::default(),
        };
        let texel = terrain.texel();
        // Droplet count scales with area so the look is resolution independent.
        let droplets = resolution * resolution / 3;
        erode(&mut terrain.heights, resolution, texel, droplets, seed);
        relax_slopes(&mut terrain.heights, resolution, texel * 1.35, 12);
        terrain.shore = shore::shape(&mut terrain.heights, resolution, texel, seed as u32);
        terrain.finish(seed as u32);
        terrain
    }

    /// A featureless plane, for asset inspection and pure instancing stress tests.
    pub fn flat(resolution: usize, size: f32, height: f32) -> Self {
        let mut terrain = Self {
            resolution,
            size,
            heights: vec![height; resolution * resolution],
            hermite: Vec::new(),
            maps: Vec::new(),
            shore: vec![[0; 4]; resolution * resolution],
            bounds: Vec::new(),
            bound_levels: Vec::new(),
            pools: Vec::new(),
            sand: Sand::default(),
        };
        terrain.finish(0);
        terrain
    }

    /// Edge length of the GPU quadtree's root tiles in metres.
    pub fn root_tile(&self) -> f32 {
        (self.size / 64.0).max(64.0)
    }

    /// Smallest quadtree cell. Cell coordinates are packed into 16 bits, and
    /// 64 surfels per cell put 0.125 m cells at 1.6 cm spacing.
    pub fn smallest_cell(&self) -> f32 {
        (self.size / 32_768.0).max(0.125)
    }

    pub fn texel(&self) -> f32 {
        self.size / self.resolution as f32
    }

    fn at(&self, x: isize, z: isize) -> f32 {
        let n = self.resolution as isize;
        self.heights[(z.clamp(0, n - 1) * n + x.clamp(0, n - 1)) as usize]
    }

    fn finish(&mut self, seed: u32) {
        let n = self.resolution;
        let rows: Vec<usize> = (0..n).collect();
        let this = &*self;
        let hermite = parallel_map(&rows, |&z| {
            (0..n as isize)
                .map(|x| {
                    let z = z as isize;
                    [
                        this.at(x, z),
                        (this.at(x + 1, z) - this.at(x - 1, z)) * 0.5,
                        (this.at(x, z + 1) - this.at(x, z - 1)) * 0.5,
                        (this.at(x + 1, z + 1) - this.at(x - 1, z + 1)
                            - this.at(x + 1, z - 1) + this.at(x - 1, z - 1)) * 0.25,
                    ]
                })
                .collect::<Vec<_>>()
        })
        .concat();
        let wetness = flow_accumulation(&self.heights, n);
        let texel = self.texel();
        let maps = parallel_map(&rows, |&z| {
            (0..n)
                .map(|x| {
                    let index = z * n + x;
                    let [h, dx, dz, _] = hermite[index];
                    let slope = (dx * dx + dz * dz).sqrt() / texel;
                    let (wx, wz) = ((x as f32 / n as f32 - 0.5) * this.size, (z as f32 / n as f32 - 0.5) * this.size);
                    let wet = wetness[index];
                    let patches = fbm2(wx / 190.0, wz / 190.0, 4, seed ^ 0xF0) * 1.7;
                    let forest = smoothstep(-0.5, 0.32, patches + wet * 0.5)
                        * smoothstep(3.0, 9.0, h)
                        * smoothstep(185.0, 105.0, h)
                        * smoothstep(0.85, 0.45, slope);
                    let grass = smoothstep(1.6, 4.0, h)
                        * smoothstep(170.0, 110.0, h)
                        * smoothstep(0.72, 0.4, slope)
                        * (0.72 + 0.5 * fbm2(wx / 17.0, wz / 17.0, 3, seed ^ 0xF1)).clamp(0.0, 1.0);
                    let [sand, dune, crag, _] = this.shore[index].map(|v| v as f32 / 255.0);
                    let forest = forest * (1.0 - sand) * (1.0 - crag * smoothstep(7.0, 4.0, h));
                    // Dune grass holds on to the crests; beaches stay bare.
                    let crest = smoothstep(0.35, 0.75, shore::dune_relief(wx, wz, 0.0).0) * smoothstep(0.35, 0.8, dune);
                    let grass = (grass * (1.0 - sand) * (1.0 - 0.7 * crag)).max(0.34 * crest);
                    [wet, this.sky_visibility(x as isize, z as isize), forest, grass]
                        .map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
                })
                .collect::<Vec<_>>()
        })
        .concat();

        self.hermite = hermite;
        self.maps = maps;

        // Level 0 cells span one texel; their four corners bound the bilinear
        // surface and the Hermite overshoot is covered by the shader's margin.
        // Dunes and ledges reach farther, so on the coast the surface itself is
        // measured every half metre or so.
        let this = &*self;
        let mut bounds: Vec<[f32; 2]> = parallel_map(&rows, |&z| {
            (0..n)
                .map(|x| {
                    let (x, z) = (x as isize, z as isize);
                    let mut range = [f32::INFINITY, f32::NEG_INFINITY];
                    let mut include = |h: f32| range = [range[0].min(h), range[1].max(h)];
                    let mut plain = true;
                    for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        include(this.at(x + dx, z + dz));
                        let last = n as isize - 1;
                        let [sand, _, crag, _] = this.shore[((z + dz).min(last) * n as isize + (x + dx).min(last)) as usize];
                        plain &= sand == 0 && crag == 0;
                    }
                    if !plain {
                        for step in 0..25 {
                            let at = |cell: isize, step: i32| (cell as f32 + step as f32 * 0.25 - n as f32 * 0.5) * texel;
                            include(this.surface(at(x, step % 5), at(z, step / 5)).0);
                        }
                    }
                    range
                })
                .collect::<Vec<_>>()
        })
        .concat();
        let mut levels = vec![0u32];
        let (mut start, mut width) = (0usize, n);
        while width > 1 {
            let half = width / 2;
            levels.push(bounds.len() as u32);
            for z in 0..half {
                for x in 0..half {
                    let cell = |dx: usize, dz: usize| bounds[start + (z * 2 + dz) * width + x * 2 + dx];
                    let four = [cell(0, 0), cell(1, 0), cell(0, 1), cell(1, 1)];
                    bounds.push([
                        four.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min),
                        four.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max),
                    ]);
                }
            }
            start = levels[levels.len() - 1] as usize;
            width = half;
        }
        self.bounds = bounds;
        self.bound_levels = levels;
    }

    /// Fraction of the sky hemisphere not blocked by surrounding terrain.
    fn sky_visibility(&self, x: isize, z: isize) -> f32 {
        let origin = self.at(x, z);
        let texel = self.texel();
        let mut sum = 0.0;
        for direction in 0..8 {
            let angle = direction as f32 * std::f32::consts::TAU / 8.0;
            let (dx, dz) = (angle.cos(), angle.sin());
            let mut horizon = 0.0f32;
            let mut distance = 1.0f32;
            while distance < 140.0 {
                let h = self.at(x + (dx * distance) as isize, z + (dz * distance) as isize);
                horizon = horizon.max((h - origin) / (distance * texel));
                distance *= 1.6;
            }
            // Cosine-weighted visible share for this azimuth: 1 - sin^2(horizon).
            sum += 1.0 / (1.0 + horizon * horizon);
        }
        sum / 8.0
    }

    /// Surface height and gradient (dh/dx, dh/dz), matching the shader's
    /// bicubic Hermite patch without its sub-metre detail octaves.
    pub fn sample(&self, x: f32, z: f32) -> (f32, f32, f32) {
        self.sand.broadly_moved(x, z, self.sample_untouched(x, z))
    }

    /// The same as it was before anyone took a spade to it.
    pub fn sample_untouched(&self, x: f32, z: f32) -> (f32, f32, f32) {
        tidepool::carved(&self.pools, x, z, self.patch(x, z))
    }

    fn patch(&self, x: f32, z: f32) -> (f32, f32, f32) {
        let texel = self.texel();
        let limit = self.resolution as f32 - 1.001;
        let u = (x / texel + self.resolution as f32 * 0.5).clamp(0.0, limit);
        let v = (z / texel + self.resolution as f32 * 0.5).clamp(0.0, limit);
        let (iu, iv) = (u as usize, v as usize);
        let (wu, du) = hermite_weights(u - iu as f32);
        let (wv, dv) = hermite_weights(v - iv as f32);
        let mut result = [0.0f32; 3];
        for (row, column) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let [h, hu, hv, huv] = self.hermite[(iv + row) * self.resolution + iu + column];
            let blend = |a: &[f32; 4], b: &[f32; 4]| {
                b[row] * (a[column] * h + a[column + 2] * hu) + b[row + 2] * (a[column] * hv + a[column + 2] * huv)
            };
            result[0] += blend(&wu, &wv);
            result[1] += blend(&du, &wv);
            result[2] += blend(&wu, &dv);
        }
        (result[0], result[1] / texel, result[2] / texel)
    }

    /// Like [`Self::sample`], plus the detail octaves the shader draws up close
    /// (`terrain_surface` in scene.wesl), so feet meet the visible ground.
    pub fn surface(&self, x: f32, z: f32) -> (f32, f32, f32) {
        self.detailed(x, z, 0.0)
    }

    /// `terrain_surface` in scene.wesl: only what samples `spacing` metres apart
    /// can show.
    pub fn detailed(&self, x: f32, z: f32, spacing: f32) -> (f32, f32, f32) {
        self.sand.moved(x, z, self.bare(x, z, spacing))
    }

    /// The same as it was before anyone took a spade to it.
    pub fn bare(&self, x: f32, z: f32, spacing: f32) -> (f32, f32, f32) {
        let (mut height, mut gx, mut gz) = self.patch(x, z);
        let [sand, dune, crag, _] = self.zones(x, z, height);
        let slope = (gx * gx + gz * gz).sqrt();
        let roughness = (0.022 + 0.085 * smoothstep(0.45, 1.0, slope)) * (1.0 - 0.97 * sand);
        let (mut wavelength, mut qx, mut qz) = (5.3, x, z);
        let mut lump = 0.0;
        for octave in 0..5 {
            let fade = 1.0 - smoothstep(wavelength * 0.22, wavelength * 0.5, spacing);
            // Rock gets its finer detail from ledges and cracks instead.
            let weight = fade * roughness * (1.0 - crag * if octave > 1 { 1.0 } else { 0.5 });
            if weight > 0.0 {
                let (value, dx, dz) = lattice_noise(qx / wavelength, qz / wavelength, 40 + octave);
                height += value * weight * wavelength;
                gx += dx * weight;
                gz += dz * weight;
                if octave == 0 {
                    lump = value * fade;
                }
            }
            wavelength *= 0.41;
            qx += 17.3;
            qz -= 9.1;
        }
        let blend = |a: Slope, b: Slope, t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t);
        let mut surface = (height, gx, gz);
        if crag > 0.0 {
            surface = blend(surface, shore::crag_relief(x, z, surface, lump, spacing), smoothstep(0.1, 0.5, crag));
        }
        if dune > 0.0 {
            let relief = shore::dune_relief(x, z, spacing);
            surface = (surface.0 + relief.0 * dune, surface.1 + relief.1 * dune, surface.2 + relief.2 * dune);
        } else if sand > 0.0 {
            surface = blend(surface, shore::beach_ripples(surface, spacing), sand);
        }
        tidepool::carved(&self.pools, x, z, surface)
    }

    /// `[sand, dunes, crags, sea]` in [0, 1], blended as the GPU's sampler does.
    /// Zero wherever `height` is not that of a coast.
    pub fn zones(&self, x: f32, z: f32, height: f32) -> [f32; 4] {
        if !(SHORE_LOW..SHORE_HIGH).contains(&height) {
            return [0.0; 4];
        }
        self.shore_map(x, z)
    }

    fn shore_map(&self, x: f32, z: f32) -> [f32; 4] {
        let n = self.resolution;
        let limit = n as f32 - 1.001;
        let u = (x / self.texel() + n as f32 * 0.5).clamp(0.0, limit);
        let v = (z / self.texel() + n as f32 * 0.5).clamp(0.0, limit);
        let (iu, iv) = (u as usize, v as usize);
        let (fu, fv) = (u.fract(), v.fract());
        let at = |du: usize, dv: usize| self.shore[(iv + dv) * n + iu + du];
        let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
        std::array::from_fn(|c| {
            let [a, b, c, d] = four.map(|cell| cell[c] as f32 / 255.0);
            let (low, high) = (a + (b - a) * fu, c + (d - c) * fu);
            low + (high - low) * fv
        })
    }

    /// Removes the grass around a point.
    pub fn mow(&mut self, x: f32, z: f32, radius: f32) {
        self.turf(x, z, radius, 0);
    }

    /// Sets how thick the grass grows around a point; about 100 is a lawn.
    pub fn turf(&mut self, x: f32, z: f32, radius: f32, amount: u8) {
        let (texel, half) = (self.texel(), self.size * 0.5);
        for (index, map) in self.maps.iter_mut().enumerate() {
            let at = |cell: usize| cell as f32 * texel - half;
            let (dx, dz) = (at(index % self.resolution) - x, at(index / self.resolution) - z);
            if dx * dx + dz * dz < (radius + texel * 0.5).powi(2) {
                map[3] = amount;
                if amount > 0 {
                    // Tended ground is not forest floor.
                    map[2] = 0;
                }
            }
        }
    }

    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.sample(x, z).0
    }

    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let (_, dx, dz) = self.sample(x, z);
        Vec3::new(-dx, 1.0, -dz).normalized_or(Vec3::new(0.0, 1.0, 0.0))
    }

    /// Height and normal of whatever carries somebody whose feet are at `p`: the
    /// floor of a tunnel, or the surface.
    pub fn footing(&self, p: Vec3) -> (f32, Vec3) {
        self.sand.cave.floor(self, p.x, p.y, p.z)
            .map_or_else(|| (self.surface(p.x, p.z).0, self.normal(p.x, p.z)), |floor| (floor, Vec3::new(0.0, 1.0, 0.0)))
    }

    /// `[wetness, sky visibility, forest density, grass density]` in [0, 1].
    pub fn map(&self, x: f32, z: f32) -> [f32; 4] {
        let n = self.resolution as f32;
        let u = ((x / self.size + 0.5) * n).clamp(0.0, n - 1.0) as usize;
        let v = ((z / self.size + 0.5) * n).clamp(0.0, n - 1.0) as usize;
        self.maps[v * self.resolution + u].map(|value| value as f32 / 255.0)
    }

    /// Finds an open, level spot between shore and forest: the natural place to
    /// begin a walk and to put the hero tree.
    pub fn find_glade(&self, seed: u64) -> Vec3 {
        let mut rng = Rng::new(seed ^ 0x61AD_E000);
        let mut best = (f32::NEG_INFINITY, Vec3::ZERO);
        for _ in 0..6000 {
            let (x, z) = (rng.signed() * self.size * 0.4, rng.signed() * self.size * 0.4);
            let (h, dx, dz) = self.sample(x, z);
            if !(6.0..42.0).contains(&h) {
                continue;
            }
            let mut relief = 0.0f32;
            let (mut sea, mut peak) = (0.0f32, 0.0f32);
            for step in 0..12 {
                let angle = step as f32 * std::f32::consts::TAU / 12.0;
                let ring = |r: f32| self.height(x + r * angle.cos(), z + r * angle.sin());
                relief = relief.max((ring(18.0) - h).abs());
                sea = sea.max(self.shore_map(x + 190.0 * angle.cos(), z + 190.0 * angle.sin())[3]);
                peak = peak.max(ring(420.0) - h);
            }
            let score = -relief * 1.4 - (dx * dx + dz * dz).sqrt() * 14.0
                + sea * 7.0
                + (peak / 22.0).min(6.0)
                + self.map(x, z)[2] * 3.0;
            if score > best.0 {
                best = (score, Vec3::new(x, h, z));
            }
        }
        if best.0 == f32::NEG_INFINITY {
            Vec3::new(0.0, self.height(0.0, 0.0), 0.0)
        } else {
            best.1
        }
    }
}

/// Cubic Hermite basis `[h00, h01, h10, h11]` and its derivative.
fn hermite_weights(t: f32) -> ([f32; 4], [f32; 4]) {
    let (t2, t3) = (t * t, t * t * t);
    (
        [2.0 * t3 - 3.0 * t2 + 1.0, 3.0 * t2 - 2.0 * t3, t3 - 2.0 * t2 + t, t3 - t2],
        [6.0 * t2 - 6.0 * t, 6.0 * t - 6.0 * t2, 3.0 * t2 - 4.0 * t + 1.0, 3.0 * t2 - 2.0 * t],
    )
}

fn raw_heights(seed: u32, n: usize, size: f32) -> Vec<f32> {
    let rows: Vec<usize> = (0..n).collect();
    let half = size * 0.5;
    parallel_map(&rows, |&row| {
        (0..n)
            .map(|column| {
                let x = (column as f32 / n as f32 - 0.5) * size;
                let z = (row as f32 / n as f32 - 0.5) * size;
                let warp_x = fbm2(x / 520.0, z / 520.0, 4, seed) * 170.0;
                let warp_z = fbm2(x / 520.0 + 31.0, z / 520.0, 4, seed ^ 1) * 170.0;
                let (wx, wz) = (x + warp_x, z + warp_z);
                let radial = (wx * wx + wz * wz).sqrt() / half;
                let island = smoothstep(0.98, 0.42, radial);
                let hills = fbm2(wx / 330.0, wz / 330.0, 5, seed ^ 2) * 0.5 + 0.5;
                let range = smoothstep(-0.12, 0.42, fbm2(x / 760.0, z / 760.0, 3, seed ^ 3) + 0.42 - radial * 0.55);
                let crest = ridged2(wx / 430.0, wz / 430.0, 7, seed ^ 4);
                let land = 7.0 + 42.0 * hills * hills + 330.0 * range * crest.powf(1.7);
                -34.0 + (34.0 + land) * island + fbm2(x / 60.0, z / 60.0, 3, seed ^ 5) * 2.5
            })
            .collect::<Vec<f32>>()
    })
    .concat()
}

/// Particle erosion: droplets roll downhill, scour where they accelerate, and
/// drop sediment where they stall. Carves the drainage that noise cannot fake.
fn erode(heights: &mut [f32], n: usize, texel: f32, droplets: usize, seed: u64) {
    const RADIUS: isize = 2;
    let mut brush = Vec::new();
    for dz in -RADIUS..=RADIUS {
        for dx in -RADIUS..=RADIUS {
            let weight = 1.0 - ((dx * dx + dz * dz) as f32).sqrt() / (RADIUS as f32 + 0.5);
            if weight > 0.0 {
                brush.push((dx, dz, weight));
            }
        }
    }
    let total: f32 = brush.iter().map(|b| b.2).sum();
    for entry in &mut brush {
        entry.2 /= total;
    }
    // Work in texel units so slopes are dimensionless.
    for height in heights.iter_mut() {
        *height /= texel;
    }
    let mut rng = Rng::new(seed ^ 0xE20D);
    let limit = (n as isize - 2 - RADIUS) as f32;
    let low = RADIUS as f32 + 1.0;
    let sample = |heights: &[f32], x: f32, z: f32| {
        let (ix, iz) = (x as usize, z as usize);
        let (u, v) = (x - ix as f32, z - iz as f32);
        let i = iz * n + ix;
        let (a, b, c, d) = (heights[i], heights[i + 1], heights[i + n], heights[i + n + 1]);
        (
            (a * (1.0 - u) + b * u) * (1.0 - v) + (c * (1.0 - u) + d * u) * v,
            (b - a) * (1.0 - v) + (d - c) * v,
            (c - a) * (1.0 - u) + (d - b) * u,
        )
    };
    for _ in 0..droplets {
        let (mut x, mut z) = (rng.range(low, limit), rng.range(low, limit));
        let (mut dx, mut dz) = (0.0f32, 0.0f32);
        let (mut speed, mut water, mut sediment) = (1.0f32, 1.0f32, 0.0f32);
        for _ in 0..48 {
            let (height, gx, gz) = sample(heights, x, z);
            if height < -2.0 / texel {
                break;
            }
            dx = dx * 0.08 - gx * 0.92;
            dz = dz * 0.08 - gz * 0.92;
            let length = (dx * dx + dz * dz).sqrt();
            if length < 1.0e-6 {
                break;
            }
            (dx, dz) = (dx / length, dz / length);
            let (nx, nz) = (x + dx, z + dz);
            if nx < low || nz < low || nx >= limit || nz >= limit {
                break;
            }
            let drop = sample(heights, nx, nz).0 - height;
            let capacity = (-drop).max(0.01) * speed * water * 4.0;
            let (ix, iz) = (x as usize, z as usize);
            if sediment > capacity || drop > 0.0 {
                let amount = if drop > 0.0 { drop.min(sediment) } else { (sediment - capacity) * 0.3 };
                sediment -= amount;
                let (u, v) = (x - ix as f32, z - iz as f32);
                let i = iz * n + ix;
                heights[i] += amount * (1.0 - u) * (1.0 - v);
                heights[i + 1] += amount * u * (1.0 - v);
                heights[i + n] += amount * (1.0 - u) * v;
                heights[i + n + 1] += amount * u * v;
            } else {
                let amount = ((capacity - sediment) * 0.28).min(-drop);
                for &(bx, bz, weight) in &brush {
                    let i = (iz as isize + bz) as usize * n + (ix as isize + bx) as usize;
                    heights[i] -= amount * weight;
                }
                sediment += amount;
            }
            speed = (speed * speed - drop * 4.0).max(0.0).sqrt().min(6.0);
            water *= 0.985;
            (x, z) = (nx, nz);
        }
    }
    for height in heights.iter_mut() {
        *height *= texel;
    }
}

/// Thermal weathering: material steeper than `talus` metres per texel slides.
fn relax_slopes(heights: &mut [f32], n: usize, talus: f32, iterations: usize) {
    for _ in 0..iterations {
        for z in 1..n - 1 {
            for x in 1..n - 1 {
                let i = z * n + x;
                for j in [i - 1, i + 1, i - n, i + n] {
                    let excess = heights[i] - heights[j] - talus;
                    if excess > 0.0 {
                        heights[i] -= excess * 0.2;
                        heights[j] += excess * 0.2;
                    }
                }
            }
        }
    }
}

/// Steepest-descent flow accumulation, log-compressed to [0, 1].
fn flow_accumulation(heights: &[f32], n: usize) -> Vec<f32> {
    let mut order: Vec<u32> = (0..(n * n) as u32).collect();
    order.sort_unstable_by(|&a, &b| heights[b as usize].total_cmp(&heights[a as usize]));
    let mut flow = vec![1.0f32; n * n];
    for index in order {
        let index = index as usize;
        let (x, z) = ((index % n) as isize, (index / n) as isize);
        let mut lowest = (heights[index], index);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (cx, cz) = (x + dx, z + dz);
                if cx >= 0 && cz >= 0 && cx < n as isize && cz < n as isize {
                    let other = (cz * n as isize + cx) as usize;
                    if heights[other] < lowest.0 {
                        lowest = (heights[other], other);
                    }
                }
            }
        }
        if lowest.1 != index {
            flow[lowest.1] += flow[index];
        }
    }
    flow.into_iter().map(|f| (f.ln() / 7.5).clamp(0.0, 1.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_is_deterministic_has_land_sea_and_a_glade() {
        let a = Terrain::generate(7, 256, 2048.0);
        let b = Terrain::generate(7, 256, 2048.0);
        assert_eq!(a.heights, b.heights);
        assert!(a.heights.iter().all(|h| h.is_finite()));
        let land = a.heights.iter().filter(|h| **h > 0.0).count() as f32 / a.heights.len() as f32;
        assert!((0.15..0.85).contains(&land), "land fraction {land}");
        assert!(a.height(-1020.0, -1020.0) < 0.0, "world border must be sea");
        assert!(a.find_glade(7).y > 5.0);
    }

    #[test]
    fn hermite_surface_interpolates_texels_and_reports_its_gradient() {
        let terrain = Terrain::generate(3, 128, 1024.0);
        let texel = terrain.texel();
        for (x, z) in [(20usize, 31usize), (64, 64), (100, 17)] {
            let (wx, wz) = ((x as f32 - 64.0) * texel, (z as f32 - 64.0) * texel);
            assert!((terrain.height(wx, wz) - terrain.heights[z * 128 + x]).abs() < 1.0e-2);
            let (px, pz) = (wx + 2.7, wz + 5.1);
            let (_, dx, dz) = terrain.sample(px, pz);
            let step = 0.05;
            let nx = (terrain.height(px + step, pz) - terrain.height(px - step, pz)) / (2.0 * step);
            let nz = (terrain.height(px, pz + step) - terrain.height(px, pz - step)) / (2.0 * step);
            assert!((dx - nx).abs() < 0.03 && (dz - nz).abs() < 0.03, "{dx} {nx} {dz} {nz}");
        }
    }

    #[test]
    fn bound_pyramid_encloses_every_descendant() {
        let terrain = Terrain::generate(5, 64, 512.0);
        let top = *terrain.bound_levels.last().unwrap() as usize;
        assert_eq!(terrain.bounds.len(), top + 1);
        for h in &terrain.heights {
            assert!(terrain.bounds[top][0] <= *h && *h <= terrain.bounds[top][1]);
        }
    }
}
