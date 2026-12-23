//! Deterministic random numbers and tileable-free gradient noise.
//!
//! Everything in the world generator is a pure function of a seed, so a given
//! seed always reproduces the same island, the same forest, and the same leaf.

use crate::geometry::implicit::Vec3;

/// SplitMix64: tiny, fast, and statistically solid for content generation.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    pub fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }

    pub fn index(&mut self, count: usize) -> usize {
        (self.next_u64() % count.max(1) as u64) as usize
    }

    pub fn direction(&mut self) -> Vec3 {
        let y = self.signed();
        let angle = self.unit() * std::f32::consts::TAU;
        let ring = (1.0 - y * y).max(0.0).sqrt();
        Vec3::new(ring * angle.cos(), y, ring * angle.sin())
    }
}

pub fn hash3(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    let mut h = seed ^ 0x9E37_79B9;
    for value in [x as u32, y as u32, z as u32] {
        h = (h ^ value).wrapping_mul(0x85EB_CA6B);
        h ^= h >> 13;
        h = h.wrapping_mul(0xC2B2_AE35);
        h ^= h >> 16;
    }
    h
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 2D gradient noise in roughly [-1, 1].
pub fn gradient2(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let corner = |cx: i32, cy: i32| {
        let angle = hash3(ix + cx, iy + cy, 0, seed) as f32 * (std::f32::consts::TAU / u32::MAX as f32);
        angle.cos() * (fx - cx as f32) + angle.sin() * (fy - cy as f32)
    };
    let (u, v) = (fade(fx), fade(fy));
    1.41 * lerp(
        lerp(corner(0, 0), corner(1, 0), u),
        lerp(corner(0, 1), corner(1, 1), u),
        v,
    )
}

/// 3D value noise in [-1, 1]; `period` > 0 makes it tile on that lattice size.
pub fn value3(p: Vec3, period: i32, seed: u32) -> f32 {
    let base = [p.x.floor(), p.y.floor(), p.z.floor()];
    let f = [fade(p.x - base[0]), fade(p.y - base[1]), fade(p.z - base[2])];
    let wrap = |v: i32| if period > 0 { v.rem_euclid(period) } else { v };
    let corner = |dx: i32, dy: i32, dz: i32| {
        hash3(
            wrap(base[0] as i32 + dx),
            wrap(base[1] as i32 + dy),
            wrap(base[2] as i32 + dz),
            seed,
        ) as f32
            * (2.0 / u32::MAX as f32)
            - 1.0
    };
    let plane = |dz: i32| {
        lerp(
            lerp(corner(0, 0, dz), corner(1, 0, dz), f[0]),
            lerp(corner(0, 1, dz), corner(1, 1, dz), f[0]),
            f[1],
        )
    };
    lerp(plane(0), plane(1), f[2])
}

pub fn fbm2(mut x: f32, mut y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amplitude, mut total) = (0.0, 0.5, 0.0);
    for octave in 0..octaves {
        sum += amplitude * gradient2(x, y, seed.wrapping_add(octave * 131));
        total += amplitude;
        amplitude *= 0.5;
        // Rotating each octave hides the lattice axes.
        (x, y) = (1.6 * x + 1.2 * y, -1.2 * x + 1.6 * y);
    }
    sum / total
}

/// Ridged multifractal in [0, 1]: sharp crests, smooth valleys.
pub fn ridged2(mut x: f32, mut y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amplitude, mut total, mut weight) = (0.0, 0.5, 0.0, 1.0f32);
    for octave in 0..octaves {
        let ridge = 1.0 - gradient2(x, y, seed.wrapping_add(octave * 131)).abs();
        let signal = ridge * ridge * weight;
        weight = (signal * 1.8).clamp(0.0, 1.0);
        sum += amplitude * signal;
        total += amplitude;
        amplitude *= 0.5;
        (x, y) = (1.6 * x + 1.2 * y, -1.2 * x + 1.6 * y);
    }
    sum / total
}

pub fn fbm3(mut p: Vec3, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amplitude, mut total) = (0.0, 0.5, 0.0);
    for octave in 0..octaves {
        sum += amplitude * value3(p, 0, seed.wrapping_add(octave * 131));
        total += amplitude;
        amplitude *= 0.5;
        p = p * 2.03;
    }
    sum / total
}

/// Tileable RGBA8 cloud volume: Perlin-like billows eroded by inverted Worley
/// cells in R/G, and higher-frequency detail in B/A.
pub fn cloud_volume(size: usize, seed: u32) -> Vec<u8> {
    let slices: Vec<usize> = (0..size).collect();
    let worley = |p: Vec3, cells: i32, salt: u32| {
        let q = p * cells as f32;
        let base = (q.x.floor() as i32, q.y.floor() as i32, q.z.floor() as i32);
        let mut nearest = 4.0f32;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let c = (base.0 + dx, base.1 + dy, base.2 + dz);
                    let h = hash3(
                        c.0.rem_euclid(cells),
                        c.1.rem_euclid(cells),
                        c.2.rem_euclid(cells),
                        seed ^ salt,
                    );
                    let point = Vec3::new(
                        c.0 as f32 + (h & 1023) as f32 / 1023.0,
                        c.1 as f32 + ((h >> 10) & 1023) as f32 / 1023.0,
                        c.2 as f32 + ((h >> 20) & 1023) as f32 / 1023.0,
                    );
                    let delta = point - q;
                    nearest = nearest.min(delta.dot(delta));
                }
            }
        }
        1.0 - nearest.sqrt().min(1.0)
    };
    let tiled_fbm = |p: Vec3, cells: i32| {
        let (mut sum, mut amplitude, mut cells) = (0.0, 0.55, cells);
        for octave in 0..4 {
            sum += amplitude * value3(p * cells as f32, cells, seed + 977 * octave);
            amplitude *= 0.5;
            cells *= 2;
        }
        sum * 0.5 + 0.5
    };
    super::parallel_map(&slices, |&z| {
        let mut slice = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let p = Vec3::new(x as f32, y as f32, z as f32) / size as f32;
                let billow = tiled_fbm(p, 4);
                let cell = worley(p, 4, 1) * 0.6 + worley(p, 8, 2) * 0.3 + worley(p, 16, 3) * 0.1;
                let body = (billow * 0.55 + cell * 0.6).clamp(0.0, 1.0);
                let detail = worley(p, 12, 4) * 0.65 + worley(p, 24, 5) * 0.35;
                for value in [body, cell, detail, tiled_fbm(p, 8)] {
                    slice.push((value.clamp(0.0, 1.0) * 255.0) as u8);
                }
            }
        }
        slice
    })
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_roughly_uniform() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        let mean = (0..10_000)
            .map(|_| {
                let value = a.unit();
                assert_eq!(value, b.unit());
                assert!((0.0..1.0).contains(&value));
                value
            })
            .sum::<f32>()
            / 10_000.0;
        assert!((mean - 0.5).abs() < 0.02, "mean {mean}");
    }

    #[test]
    fn gradient_noise_is_continuous_and_bounded() {
        for step in 0..4000 {
            let x = step as f32 * 0.013 - 20.0;
            let here = gradient2(x, x * 0.37, 3);
            let next = gradient2(x + 1.0e-3, x * 0.37, 3);
            assert!(here.abs() <= 1.01);
            assert!((here - next).abs() < 0.02, "discontinuity near {x}");
        }
    }

    #[test]
    fn periodic_value_noise_tiles() {
        let p = Vec3::new(0.3, 1.7, 2.2);
        let shifted = p + Vec3::new(4.0, 8.0, -4.0);
        assert!((value3(p, 4, 9) - value3(shifted, 4, 9)).abs() < 1.0e-5);
    }
}
