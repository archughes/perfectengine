//! What the coast is made of: smooth beaches, fields of small dunes and rocky
//! crags, one giving way to the next every few dozen metres.
//!
//! Zones follow the lie of the land. Headlands and steep slopes are bare rock,
//! bays collect sand, and where the wind has room the sand is blown into dunes.
//! The height grid only holds the broad shape of each. Crests, ledges and
//! ripples are formulas (`shore_relief` here and in scene.wesl), so they stay
//! sharp at any distance and feet meet exactly what is drawn.

use super::noise::{fbm2, ridged2, smoothstep};
use super::terrain::{lattice_noise, shader_hash};

/// Direction the prevailing wind blows in; dunes lie across it.
pub const WIND: (f32, f32) = (0.764_842, 0.644_218);
/// Heights between which the coast has zones of its own.
pub const SHORE_LOW: f32 = -6.0;
pub const SHORE_HIGH: f32 = 14.0;

/// Per texel: `[sand, dunes, crags, sea]`. The first three are zero away from the
/// coast; the last says how deep the water was before sand filled it.
pub type Zones = Vec<[u8; 4]>;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Mean over a square of `2 radius + 1` cells, clamped at the borders.
fn blur(values: &[f32], n: usize, radius: usize) -> Vec<f32> {
    let pass = |source: &[f32], step: usize, stride: usize| {
        let mut result = vec![0.0f32; n * n];
        let last = n as isize - 1;
        for line in 0..n {
            let at = |i: isize| source[line * stride + i.clamp(0, last) as usize * step] as f64;
            let mut sum: f64 = (-(radius as isize)..=radius as isize).map(at).sum();
            for i in 0..n as isize {
                result[line * stride + i as usize * step] = (sum / (2 * radius + 1) as f64) as f32;
                sum += at(i + radius as isize + 1) - at(i - radius as isize);
            }
        }
        result
    };
    pass(&pass(values, 1, n), n, 1)
}

/// Cells to the nearest one where `inside` is false.
fn distance_field(inside: &[bool], n: usize) -> Vec<f32> {
    let mut d: Vec<f32> = inside.iter().map(|&is| if is { 1.0e6 } else { 0.0 }).collect();
    let far = std::f32::consts::SQRT_2;
    for z in 0..n {
        for x in 0..n {
            let i = z * n + x;
            if x > 0 { d[i] = d[i].min(d[i - 1] + 1.0); }
            if z > 0 {
                d[i] = d[i].min(d[i - n] + 1.0);
                if x > 0 { d[i] = d[i].min(d[i - n - 1] + far); }
                if x + 1 < n { d[i] = d[i].min(d[i - n + 1] + far); }
            }
        }
    }
    for z in (0..n).rev() {
        for x in (0..n).rev() {
            let i = z * n + x;
            if x + 1 < n { d[i] = d[i].min(d[i + 1] + 1.0); }
            if z + 1 < n {
                d[i] = d[i].min(d[i + n] + 1.0);
                if x > 0 { d[i] = d[i].min(d[i + n - 1] + far); }
                if x + 1 < n { d[i] = d[i].min(d[i + n + 1] + far); }
            }
        }
    }
    d
}

/// Larger of two heights, with the corner between them rounded off.
fn soft_max(a: f32, b: f32, round: f32) -> f32 {
    let overlap = (round - (a - b).abs()).max(0.0);
    a.max(b) + overlap * overlap / (4.0 * round)
}

/// Heaps sand and rock against the coast and says which lies where. Land more
/// than about forty metres from the water keeps its height exactly.
pub fn shape(heights: &mut [f32], n: usize, texel: f32, seed: u32) -> Zones {
    let cells = |metres: f32| ((metres / texel).round() as usize).max(1);
    let land: Vec<bool> = heights.iter().map(|&h| h > 0.0).collect();
    let sea: Vec<bool> = land.iter().map(|&is| !is).collect();
    // Metres from the waterline, positive on land. Smoothing it straightens
    // the ragged edge that the gullies leave.
    let ashore = distance_field(&land, n);
    let afloat = distance_field(&sea, n);
    let raw: Vec<f32> = ashore.iter().zip(&afloat).map(|(a, b)| ((a - b) * texel).clamp(-160.0, 160.0)).collect();
    let inward = blur(&blur(&raw, n, cells(9.0)), n, cells(7.0));
    // Share of open water around a point: high off headlands, low in bays.
    let water: Vec<f32> = sea.iter().map(|&is| is as u8 as f32).collect();
    let open = blur(&water, n, cells(75.0));
    let relief = blur(&heights.iter().map(|h| h.clamp(0.0, 60.0)).collect::<Vec<_>>(), n, cells(34.0));
    let broad = blur(&blur(heights, n, cells(5.0)), n, cells(3.0));
    let slopes: Vec<f32> = (0..n * n)
        .map(|index| {
            let (x, z) = (index % n, index / n);
            let along = heights[z * n + (x + 1).min(n - 1)] - heights[z * n + x.saturating_sub(1)];
            let across = heights[(z + 1).min(n - 1) * n + x] - heights[z.saturating_sub(1) * n + x];
            (along * along + across * across).sqrt() / (2.0 * texel)
        })
        .collect();
    let slopes = blur(&slopes, n, cells(3.0));
    let at = |x: isize, z: isize| z.clamp(0, n as isize - 1) as usize * n + x.clamp(0, n as isize - 1) as usize;

    let place = |index: usize| {
        let at = |cell: usize| (cell as f32 - n as f32 * 0.5) * texel;
        (at(index % n), at(index / n))
    };

    // How rocky and how windblown each stretch of the waterline is.
    let mut kinds = vec![(0.0f32, 0.0f32); n * n];
    for index in (0..n * n).filter(|&index| inward[index].abs() < 16.0f32.max(4.0 * texel)) {
        let (x, z) = place(index);
        let steep = relief[index] / (9.0 * (1.0 - open[index]).max(0.15));
        // Exposure, steepness, and a slow drift of its own.
        let rock = 2.6 * (open[index] - 0.5) + 0.75 * (steep - 0.45) + 0.85 * fbm2(x / 120.0, z / 120.0, 2, seed ^ 0x51);
        let crag = smoothstep(0.16, 0.32, rock);
        let fetch = (1..5)
            .filter(|&step| {
                let reach = step as f32 * 40.0 / texel;
                sea[at((index % n) as isize - (WIND.0 * reach) as isize, (index / n) as isize - (WIND.1 * reach) as isize)]
            })
            .count() as f32 / 4.0;
        let blown = 0.3 * (fetch - 0.5) + 0.9 * fbm2(x / 95.0, z / 95.0, 2, seed ^ 0x52) - 0.4 * (steep - 0.4);
        kinds[index] = (crag, smoothstep(-0.08, 0.1, blown));
    }
    // Land and sea bed take after the nearest stretch, so that a beach goes on
    // under the water as it began above it.
    let coast: Vec<usize> = (0..n * n).filter(|&index| (-130.0..42.0).contains(&inward[index])).collect();
    let (mut crags, mut dunes) = (vec![0.0f32; n * n], vec![0.0f32; n * n]);
    for &index in &coast {
        let (mut column, mut row) = ((index % n) as f32, (index / n) as f32);
        for _ in 0..4 {
            let (c, r) = (column.round() as isize, row.round() as isize);
            let (gx, gz) = (inward[at(c + 1, r)] - inward[at(c - 1, r)], inward[at(c, r + 1)] - inward[at(c, r - 1)]);
            let step = inward[at(c, r)] / texel / (gx * gx + gz * gz).sqrt().max(1.0e-3);
            column -= gx * step;
            row -= gz * step;
        }
        (crags[index], dunes[index]) = kinds[at(column.round() as isize, row.round() as isize)];
    }
    let (crags, dunes) = (blur(&crags, n, cells(6.0)), blur(&dunes, n, cells(6.0)));

    let byte = |v: f32| (v * 255.0 + 0.5) as u8;
    let mut zones: Zones = heights.iter().map(|&h| [0, 0, 0, byte(smoothstep(0.0, -4.0, h))]).collect();
    for index in coast {
        let d = inward[index];
        let (x, z) = place(index);
        let crag = crags[index];
        let dune = dunes[index] * (1.0 - crag);

        // Beach: a gentle ramp up to a berm, then nearly level ground. Offshore the
        // bed falls evenly for forty metres, which lets breakers roll in.
        let (top, width) = (2.3 + 0.5 * dune, 27.0 + 13.0 * dune);
        let below = (-(d + width)).max(0.0);
        let sand_profile = if d > 0.0 { top + 0.03 * d } else { top * (1.0 + d.max(-width) / width) } - 0.07 * below - 0.0005 * below * below
            - 0.03 * (below - 45.0).max(0.0).powi(2);
        // Crag: ground that climbs quickly out of deep water.
        let edge = 17.0;
        let below = (-(d + edge)).max(0.0);
        // Ribs of harder rock stand out, with inlets worn between them.
        let ribs = ridged2(x / 34.0, z / 34.0, 3, seed ^ 0x53) - 0.42;
        let crag_profile = 5.2 * (1.0 + d.clamp(-edge, 0.0) / edge) - 0.42 * below
            + 7.0 * ribs * smoothstep(-34.0, -14.0, d) * smoothstep(20.0, 4.0, d);
        let profile = lerp(sand_profile, crag_profile, crag) - 0.2 * (d - 12.0).max(0.0);
        let h = heights[index];
        // The banks behind a beach are bare rock too, where they are too steep
        // for soil. Ledges replace the rounded lumps that rain left there.
        let bank = smoothstep(0.42, 0.7, slopes[index]) * smoothstep(42.0, 28.0, d) * smoothstep(-6.0, 2.0, d)
            * smoothstep(SHORE_HIGH, 9.5, h) * smoothstep(1.8, 3.2, h);
        let h = lerp(h, broad[index], 0.85 * bank);
        let mut shaped = if d < 30.0 { soft_max(h, profile, 0.6) } else { h };

        let near = smoothstep(30.0, 14.0, d);
        let sand = (1.0 - crag) * near * smoothstep(4.6, 3.2, shaped) * smoothstep(SHORE_LOW, -4.0, shaped);
        // Whatever still pokes out of the beach is worn down.
        shaped = lerp(shaped, shaped.min(profile + 0.25), sand * smoothstep(1.6, 0.4, h - profile));
        // Beach cusps: shallow bays a dozen metres apart where waves run up.
        let wave = |a: f32| ((x * a.cos() + z * a.sin()) * (std::f32::consts::TAU / 12.5) * 1.1547).cos();
        let cusps = (wave(0.3) + wave(0.3 + 2.0944) + wave(0.3 + 4.1888)) / 3.0;
        shaped += 0.16 * cusps * sand * (1.0 - dune) * smoothstep(-0.4, 0.3, shaped) * smoothstep(1.7, 0.9, shaped);
        heights[index] = shaped;

        let dune = (dune * smoothstep(1.2, 2.0, shaped)).min(sand);
        let crag = crag * smoothstep(26.0, 12.0, d) * smoothstep(9.0, 6.5, shaped) * smoothstep(SHORE_LOW, -4.0, shaped);
        let crag = crag.max(bank * (1.0 - sand));
        zones[index][..3].copy_from_slice(&[sand, dune, crag].map(byte));
    }
    zones
}

// ------------------------------------------------------------------ relief

/// A height and its gradient.
pub type Slope = (f32, f32, f32);

/// Mini-dunes: a gentle windward side, a sharp crest and a steep slip face.
/// Taller parts of a ridge lag behind, which bends it into crescents.
pub fn dune_relief(x: f32, z: f32, spacing: f32) -> Slope {
    let fade = 1.0 - smoothstep(0.5, 1.7, spacing);
    if fade <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    const LENGTH: f32 = 7.6;
    const CREST: f32 = 0.8;
    let (along, across) = (x * WIND.0 + z * WIND.1, z * WIND.0 - x * WIND.1);
    let (size, size_s, size_t) = lattice_noise(along / 15.0, across / 7.0, 80);
    let (bend, bend_s, bend_t) = lattice_noise(along / 29.0, across / 19.0, 81);
    let phase = (along + 2.6 * size + 5.0 * bend) / LENGTH;
    let phase_s = (1.0 + 2.6 * size_s / 15.0 + 5.0 * bend_s / 29.0) / LENGTH;
    let phase_t = (2.6 * size_t / 7.0 + 5.0 * bend_t / 19.0) / LENGTH;
    let u = phase - phase.floor();
    let (shape, rate) = if u < CREST {
        let v = u / CREST;
        (v * (0.35 + 0.65 * v), (0.35 + 1.3 * v) / CREST)
    } else {
        let v = (u - CREST) / (1.0 - CREST);
        ((1.0 - v) * (1.0 - 0.25 * v), (0.5 * v - 1.25) / (1.0 - CREST))
    };
    let tall = 0.76 + 0.42 * size;
    let mut height = tall * shape;
    let mut s = tall * rate * phase_s + 0.42 * size_s / 15.0 * shape;
    let mut t = tall * rate * phase_t + 0.42 * size_t / 7.0 * shape;
    // Wind ripples, a hand's width apart, on everything but the slip face.
    let fine = (1.0 - smoothstep(0.02, 0.05, spacing)) * smoothstep(1.0, 0.94, u / CREST);
    if fine > 0.0 {
        let angle = along * 52.0 + 9.0 * size + 21.0 * bend;
        height += 0.004 * fine * angle.sin();
        let rate = 0.004 * fine * angle.cos();
        s += rate * (52.0 + 9.0 * size_s / 15.0 + 21.0 * bend_s / 29.0);
        t += rate * (9.0 * size_t / 7.0 + 21.0 * bend_t / 19.0);
    }
    (height * fade, (s * WIND.0 - t * WIND.1) * fade, (s * WIND.1 + t * WIND.0) * fade)
}

/// Rock broken along joints: tilted flat blocks, staggered like bricks, with
/// cracks of depth `crack` in between. `joint` is half a crack's width, in blocks.
fn blocks(x: f32, z: f32, joint: f32, crack: f32, salt: u32) -> Slope {
    let hash = |cx: f32, cz: f32| shader_hash(cx as i32 as u32 ^ shader_hash(cz as i32 as u32 ^ shader_hash(salt)));
    let ramp = |f: f32| {
        let u = ((f - 0.5) / (2.0 * joint) + 0.5).clamp(0.0, 1.0);
        (u, if u > 0.0 && u < 1.0 { 0.5 / joint } else { 0.0 })
    };
    let x0 = (x - 0.5).floor();
    let fx = x - 0.5 - x0;
    let column = |dx: f32| -> Slope {
        let shifted = z + (hash(x0 + dx, 9999.0) >> 8) as f32 / 16_777_216.0;
        let z0 = (shifted - 0.5).floor();
        let fz = shifted - 0.5 - z0;
        let block = |dz: f32| -> Slope {
            let own = hash(x0 + dx, z0 + dz);
            let more = shader_hash(own);
            let tilt = |bits: u32| ((bits & 0xffff) as f32 / 65_536.0 - 0.5) * 0.8;
            let (tx, tz) = (tilt(more), tilt(more >> 16));
            let level = (own >> 8) as f32 / 16_777_216.0 * 1.6 - 0.8;
            (level + tx * (fx - dx) + tz * (fz - dz), tx, tz)
        };
        let (a, b) = (block(0.0), block(1.0));
        let (v, dv) = ramp(fz);
        // Cracks are deepest in the middle of a joint.
        (
            lerp(a.0, b.0, v) - 4.0 * crack * v * (1.0 - v),
            lerp(a.1, b.1, v),
            lerp(a.2, b.2, v) + dv * (b.0 - a.0 - 4.0 * crack * (1.0 - 2.0 * v)),
        )
    };
    let (a, b) = (column(0.0), column(1.0));
    let (u, du) = ramp(fx);
    (
        lerp(a.0, b.0, u) - 4.0 * crack * u * (1.0 - u),
        lerp(a.1, b.1, u) + du * (b.0 - a.0 - 4.0 * crack * (1.0 - 2.0 * u)),
        lerp(a.2, b.2, u),
    )
}

/// Tilt of the rock beds, how thick a pair of them is, and the thin one's share.
const DIP: (f32, f32) = (0.11, -0.17);
const BED: f32 = 1.4;
const THIN: f32 = 0.36;

/// Turns a slope into ledges: jointed blocks, stepped along tilted beds.
/// `lump` is any slow noise; it keeps the joints from running dead straight.
pub fn crag_relief(x: f32, z: f32, ground: Slope, lump: f32, spacing: f32) -> Slope {
    let (mut h, mut gx, mut gz) = ground;
    // Two sets of joints, neither parallel to the other.
    for (size, cos, sin, tall, crack, salt) in
        [(5.6f32, 0.921_061, 0.389_418, 1.5f32, 0.12f32, 84), (1.9, 0.540_302, 0.841_471, 0.42, 0.0, 85)]
    {
        let fade = 1.0 - smoothstep(size * 0.22, size * 0.5, spacing);
        if fade <= 0.0 {
            break;
        }
        let (u, v) = ((x * cos + z * sin) / size + 0.35 * lump, (z * cos - x * sin) / size - 0.25 * lump);
        let (value, du, dv) = blocks(u, v, (0.04f32).max(spacing / size), crack, salt);
        let tall = tall * fade;
        h += tall * value;
        gx += tall * (du * cos - dv * sin) / size;
        gz += tall * (du * sin + dv * cos) / size;
    }
    let bed = (h - x * DIP.0 - z * DIP.1) / BED;
    let (bx, bz) = ((gx - DIP.0) / BED, (gz - DIP.1) / BED);
    let pair = bed.floor();
    // Thin and thick beds take turns.
    let (from, thick) = if bed - pair < THIN { (0.0, THIN) } else { (THIN, 1.0 - THIN) };
    let step = (bed - pair - from) / thick;
    // Risers get wider where samples are too far apart to catch them.
    let riser = (1.6 * spacing * (bx * bx + bz * bz).sqrt() / thick).clamp(0.15, 1.0);
    const TREAD: f32 = 0.14;
    let climb = ((step - 1.0 + riser) / riser).max(0.0);
    let rate = TREAD + if climb > 0.0 { (1.0 - TREAD) / riser } else { 0.0 };
    let level = pair + from + thick * (TREAD * step + (1.0 - TREAD) * climb);
    (level * BED + x * DIP.0 + z * DIP.1, rate * bx * BED + DIP.0, rate * bz * BED + DIP.1)
}

/// Ripples that waves leave on wet sand. They follow the contours.
pub fn beach_ripples(ground: Slope, spacing: f32) -> Slope {
    let (h, gx, gz) = ground;
    let slope = (gx * gx + gz * gz).sqrt();
    let amount = (1.0 - smoothstep(0.02, 0.05, spacing)) * smoothstep(-1.5, -0.2, h) * smoothstep(0.75, 0.35, h)
        * smoothstep(0.035, 0.065, slope) * smoothstep(0.16, 0.1, slope);
    let angle = h * 620.0;
    let rate = 0.003 * amount * angle.cos() * 620.0;
    (h + 0.003 * amount * angle.sin(), gx * (1.0 + rate), gz * (1.0 + rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::noise::Rng;
    use crate::world::terrain::Terrain;

    fn island() -> &'static Terrain {
        static ISLAND: std::sync::OnceLock<Terrain> = std::sync::OnceLock::new();
        ISLAND.get_or_init(|| Terrain::generate(7, 512, 1024.0))
    }

    /// Random points of the coast whose zones satisfy a condition.
    fn points(count: usize, wanted: impl Fn(f32, [f32; 4]) -> bool) -> Vec<(f32, f32)> {
        let (terrain, mut rng) = (island(), Rng::new(5));
        let found: Vec<_> = (0..400_000)
            .map(|_| (rng.signed() * 500.0, rng.signed() * 500.0))
            .filter(|&(x, z)| {
                let height = terrain.height(x, z);
                wanted(height, terrain.zones(x, z, height))
            })
            .take(count)
            .collect();
        assert!(found.len() > count / 4, "only {} of {count} points", found.len());
        found
    }

    #[test]
    fn zones_are_deterministic_and_all_present() {
        let (mut a, mut b) = (island().heights.clone(), island().heights.clone());
        assert_eq!(shape(&mut a, 512, 2.0, 7), shape(&mut b, 512, 2.0, 7));
        assert_eq!(a, b);
        let shore = &island().shore;
        for zone in 0..3 {
            let pure = shore.iter().filter(|cell| cell[zone] > 230).count();
            assert!(pure > 150, "zone {zone} covers {pure} cells");
        }
        // Sand and rock share the ground; dunes are made of sand.
        assert!(shore.iter().all(|cell| cell[0] as u32 + cell[2] as u32 <= 257 && cell[1] <= cell[0].saturating_add(2)));
    }

    #[test]
    fn inland_heights_are_left_alone() {
        let mut heights = vec![20.0f32; 256 * 256];
        for (index, height) in heights.iter_mut().enumerate() {
            if index % 256 < 100 {
                *height = -20.0;
            }
        }
        let before = heights.clone();
        let zones = shape(&mut heights, 256, 2.0, 3);
        for index in (0..256 * 256).filter(|index| index % 256 > 118) {
            assert_eq!(heights[index], before[index]);
            assert_eq!(zones[index], [0; 4]);
        }
    }

    #[test]
    fn beaches_are_smooth_and_crags_are_not() {
        let roughness = |x: f32, z: f32| {
            // How far the middle of a metre departs from its two ends.
            let at = |dx: f32, dz: f32| island().surface(x + dx, z + dz).0;
            (at(0.0, 0.0) - 0.5 * (at(0.5, 0.0) + at(-0.5, 0.0))).abs().max((at(0.0, 0.0) - 0.5 * (at(0.0, 0.5) + at(0.0, -0.5))).abs())
        };
        let mean = |points: Vec<(f32, f32)>| points.iter().map(|&(x, z)| roughness(x, z)).sum::<f32>() / points.len() as f32;
        let sand = mean(points(400, |h, zones| (0.3..2.0).contains(&h) && zones[0] > 0.97 && zones[1] < 0.01));
        let rock = mean(points(400, |h, zones| (0.3..5.0).contains(&h) && zones[2] > 0.97));
        assert!(sand < 0.012, "sand {sand}");
        assert!(rock > 0.08, "rock {rock}");
    }

    #[test]
    fn dunes_climb_gently_with_the_wind_and_drop_steeply() {
        let (step, count) = (0.05f32, 40_000);
        let at = |i: usize| dune_relief(i as f32 * step * WIND.0 + 3.0, i as f32 * step * WIND.1 - 11.0, 0.06).0;
        let rises: Vec<f32> = (0..count).map(|i| (at(i + 1) - at(i)) / step).collect();
        let up = rises.iter().filter(|rise| **rise > 0.0).count() as f32 / count as f32;
        assert!((0.7..0.9).contains(&up), "climbing {up}");
        let mean = |sign: f32| {
            let side: Vec<f32> = rises.iter().map(|rise| rise * sign).filter(|rise| *rise > 0.0).collect();
            side.iter().sum::<f32>() / side.len() as f32
        };
        assert!(mean(-1.0) > 2.5 * mean(1.0), "{} against {}", mean(-1.0), mean(1.0));
        let highest = (0..count).map(at).fold(0.0, f32::max);
        assert!((0.8..1.3).contains(&highest), "{highest}");
    }

    #[test]
    fn reliefs_report_their_gradients() {
        let mut rng = Rng::new(9);
        let ground = |x: f32, z: f32| (0.4 + 0.06 * x + 0.02 * z, 0.06, 0.02);
        let kinds: [(&str, f32, &dyn Fn(f32, f32) -> Slope); 3] = [
            ("dunes", 0.001, &|x, z| dune_relief(x, z, 0.0)),
            ("ripples", 0.0005, &|x, z| beach_ripples(ground(x, z), 0.0)),
            ("crags", 0.0005, &|x, z| crag_relief(x, z, ground(x, z), 0.0, 0.0)),
        ];
        for (name, step, relief) in kinds {
            let close = (0..500)
                .filter(|_| {
                    let (x, z) = (rng.signed() * 4.0, rng.signed() * 4.0);
                    let (_, gx, gz) = relief(x, z);
                    let nx = (relief(x + step, z).0 - relief(x - step, z).0) / (2.0 * step);
                    let nz = (relief(x, z + step).0 - relief(x, z - step).0) / (2.0 * step);
                    (gx - nx).abs() < 0.03 + 0.05 * gx.abs() && (gz - nz).abs() < 0.03 + 0.05 * gz.abs()
                })
                .count();
            // Only edges, where there is no single gradient, may disagree.
            assert!(close > 470, "{name}: {close} of 500");
        }
    }

    /// `cell_bound` in traverse.wesl must enclose every surfel of its cell.
    #[test]
    fn bounds_contain_the_detailed_surface() {
        let terrain = island();
        let mut rng = Rng::new(3);
        for (x, z) in points(20_000, |h, zones| (-6.0..9.0).contains(&h) && zones[0] + zones[2] > 0.0) {
            let texel = terrain.texel();
            let cell = |c: f32| (c / texel + 256.0) as usize;
            let [low, high] = terrain.bounds[cell(z) * 512 + cell(x)];
            let height = terrain.detailed(x, z, rng.unit().powi(3) * 3.0).0;
            let reach = (high - low) * 0.55 + 0.9;
            assert!((height - (low + high) * 0.5).abs() < reach, "{height} at {x} {z} outside {low}..{high}");
        }
    }
}
