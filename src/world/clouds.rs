//! Clouds: heaps, ripples and streaks of soft puffs that drift with the wind.
//!
//! The shapes are ordinary surfel assets. Where they float is worked out afresh
//! for every frame from nothing but the time, the weather and the camera, so
//! the sky needs no state and the same moment always looks the same.

use std::convert::Infallible;
use std::f32::consts::TAU;

use crate::geometry::implicit::Vec3;
use super::asset::{Material, Shape, SourceSurfel, SurfelAsset};
use super::holes::Body;
use super::noise::{fbm2, fbm3, hash3, smoothstep, value3, Rng};
use super::parallel_map;
use super::props::sample_shell;
use super::renderer::Environment;
use super::scatter::Instance;
use super::terrain::lattice_noise;

/// The most clouds one frame can hold.
pub const MAX_CLOUDS: usize = SHEETS[0].count() + SHEETS[1].count() + SHEETS[2].count();
/// Height of the flat undersides of the lowest clouds.
pub const BASE: f32 = 700.0;

/// The most clouds whose insides are drawn at once.
pub const MAX_FILLINGS: usize = 8;

/// Root clusters of the shapes a sky is put together from, one list per sheet:
/// cumulus, mackerel ripples, cirrus.
#[derive(Clone, Debug, Default)]
pub struct Shapes {
    pub roots: [Vec<u32>; 3],
    /// By root: what it is filled with, if anything, and where its surface is.
    pub insides: Vec<(u32, Option<u32>, Body)>,
}

impl Shapes {
    fn inside(&self, root: u32) -> Option<&(u32, Option<u32>, Body)> {
        self.insides.iter().find(|inside| inside.0 == root)
    }

    pub fn body(&self, root: u32) -> Option<&Body> {
        self.inside(root).map(|inside| &inside.2)
    }

    pub fn filling(&self, root: u32) -> Option<u32> {
        self.inside(root)?.1
    }
}

/// One layer of clouds. They stand on a square lattice that drifts with the
/// wind and repeats itself around the camera.
struct Sheet {
    side: i32,
    spacing: f32,
    altitude: f32,
    /// Metres per second downwind.
    speed: f32,
    size: (f32, f32),
}

impl Sheet {
    const fn count(&self) -> usize {
        (self.side * self.side) as usize
    }

    fn half(&self) -> f32 {
        self.side as f32 * self.spacing * 0.5
    }
}

const SHEETS: [Sheet; 3] = [
    Sheet { side: 18, spacing: 940.0, altitude: BASE, speed: 7.0, size: (0.55, 1.5) },
    Sheet { side: 8, spacing: 2300.0, altitude: 2300.0, speed: 6.0, size: (0.8, 1.3) },
    Sheet { side: 7, spacing: 3600.0, altitude: 5200.0, speed: 9.0, size: (0.8, 1.4) },
];

/// Weather wanders: within minutes a clear sky gathers clouds and loses them
/// again, around the amount asked for. Each sheet keeps its own time. The low
/// cumulus stays near the request; the higher sheets come and go more freely.
fn cover(sheet: usize, environment: &Environment) -> f32 {
    let wish = environment.cloudiness;
    let layer = sheet as f32;
    let mood = lattice_noise(environment.time * 0.006 + layer * 37.0, layer * 11.0 + 0.4, 190).0;
    let live = smoothstep(0.0, 0.2, wish) * (1.0 - smoothstep(0.85, 1.0, wish));
    let (swing, bias) = if sheet == 0 { (0.3, 0.0) } else { (0.6, 0.15) };
    // None at all in a sky asked to be clear.
    (wish + (swing * mood - bias) * live).clamp(0.0, 1.0) * smoothstep(0.0, 0.05, wish)
}

/// Metres per second that a cloud moves with its sheet.
pub fn drift(seed: u32, environment: &Environment) -> Vec3 {
    let (sin, cos) = environment.wind_heading.sin_cos();
    Vec3::new(cos, 0.0, sin) * SHEETS[(seed >> 16) as usize % SHEETS.len()].speed
}

/// Every cloud that can be seen from `eye` at this moment, in the order of
/// their seeds, which never change hands.
pub fn drifting(shapes: &Shapes, environment: &Environment, eye: Vec3) -> Vec<Instance> {
    let mut clouds = Vec::new();
    let (sin, cos) = environment.wind_heading.sin_cos();
    for (index, (sheet, roots)) in SHEETS.iter().zip(&shapes.roots).enumerate() {
        let cover = cover(index, environment);
        if cover <= 0.0 || roots.is_empty() {
            continue;
        }
        let half = sheet.half();
        let wrap = |offset: f32| (offset + half).rem_euclid(2.0 * half) - half;
        let drift = sheet.speed * environment.time;
        // Clouds grow together and close the sky once the cover is nearly full.
        let closing = smoothstep(0.7, 1.0, cover);
        for cell in 0..sheet.side * sheet.side {
            let (i, j) = (cell % sheet.side, cell / sheet.side);
            let mut rng = Rng::new(hash3(i, j, index as i32, 0xC10D) as u64);
            let mut place = |cell: i32, drift: f32, eye: f32| {
                wrap((cell as f32 + 0.5 + rng.signed() * 0.42) * sheet.spacing + drift - eye)
            };
            let (x, z) = (place(i, drift * cos, eye.x), place(j, drift * sin, eye.z));
            // They gather in fields with open sky between them, and each has a
            // slow life of its own.
            let period = sheet.side / 2;
            let field = value3(Vec3::new(i as f32, j as f32, 0.0) * (period as f32 / sheet.side as f32), period, 77 + index as u32);
            let breath = (environment.time * rng.range(0.008, 0.02) + rng.unit() * TAU).sin();
            let rank = (0.5 + 0.5 * rng.signed() + 0.3 * field).clamp(0.0, 1.0) + 0.05 * breath;
            let grown = smoothstep(0.0, 0.42, cover * 1.45 - rank);
            // Nothing is left of a cloud by the time it wraps around.
            let near = 1.0 - smoothstep(0.86, 0.99, x.abs().max(z.abs()) / half);
            // Small ones are the most common.
            let size = rng.unit();
            // Young clouds are wisps: they thicken as they grow.
            let formed = grown * near;
            let opacity = (255.0 * smoothstep(0.0, 0.4, formed)) as u32;
            let scale = (sheet.size.0 + (sheet.size.1 - sheet.size.0) * (size * size).max(0.7 * closing)) * (1.0 + 0.75 * closing) * formed;
            let lift = rng.unit();
            let yaw = if index == 0 { rng.unit() * TAU } else { rng.signed() * 0.2 - environment.wind_heading };
            let root = roots[rng.index(roots.len())];
            if opacity == 0 {
                continue;
            }
            let position = Vec3::new(eye.x + x, sheet.altitude * (1.0 + 0.12 * lift), eye.z + z);
            let seed = (index as u32) << 16 | cell as u32;
            clouds.push(Instance {
                flags: Instance::CLOUD | Instance::MOVING | opacity << Instance::SHAKE_SHIFT,
                ..Instance::new(position, yaw, scale, root, seed)
            });
        }
    }
    clouds
}

/// One shape of cloud, ready to be stored.
pub struct Cloud {
    pub sheet: usize,
    pub shell: SurfelAsset,
    /// Looser puffs for its inside, only drawn when that can be seen.
    pub filling: Option<SurfelAsset>,
    pub body: Body,
}

/// Builds every shape.
pub fn assets(seed: u64) -> Vec<Cloud> {
    let jobs: Vec<(usize, u64)> = [6, 2, 2].iter().enumerate().flat_map(|(sheet, &count)| (0..count).map(move |index| (sheet, index))).collect();
    parallel_map(&jobs, |&(sheet, index)| {
        let seed = seed * 53 + index;
        let name = |part: &str| format!("cloud-{part}-{sheet}-{seed}");
        let keep = |part: &str, what: &str, puffs| super::cache::keep(&name(part), || SurfelAsset::build(what, puffs));
        if sheet == 0 {
            let (shell, filling, body) = cumulus(seed, index as f32 / 5.0);
            let filling = Some(keep("filling", "cloud filling", filling));
            return Cloud { sheet, shell: keep("shell", "cumulus", shell), filling, body };
        }
        let (what, puffs) = if sheet == 1 { ("mackerel", mackerel(seed)) } else { ("cirrus", cirrus(seed)) };
        let body = Body::around(&puffs, 50.0);
        Cloud { sheet, shell: keep("shell", what, puffs), filling: None, body }
    })
}

/// A puff of vapour. The three colour channels tell the shader how thin it is,
/// how open to the sky, and how icy; opacity takes the place of occlusion.
fn puff(position: Vec3, normal: Vec3, radius: f32, opacity: f32, [thin, open, ice]: [f32; 3]) -> SourceSurfel {
    SourceSurfel {
        shape: Shape::Sheer,
        ao: opacity,
        closed: false,
        ..SourceSurfel::disc(position, normal, radius, [thin, open, ice], Material::Cloud)
    }
}

/// Centre and radius of one billow.
type Hump = (Vec3, f32);

fn hump(p: Vec3, (center, radius): Hump) -> f32 {
    (p - center).length() - radius
}

/// Union with a rounded fillet of size `k`.
fn blend(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// A heap: billows upon billows, on a flat bottom at y = 0. The first ones are
/// low and ragged, the last ones tower. Returns its skin, what fills it, and
/// where its surface is.
fn cumulus(seed: u64, build: f32) -> (Vec<SourceSurfel>, Vec<SourceSurfel>, Body) {
    let mut rng = Rng::new(seed ^ 0xC0_0001);
    let length = rng.range(230.0, 330.0) + 90.0 * build;
    let count = 7 + rng.index(4);
    let mut body: Vec<Hump> = (0..count)
        .map(|index| {
            let t = (index as f32 + 0.5) / count as f32 * 2.0 - 1.0;
            let radius = (rng.range(55.0, 100.0) + 45.0 * build) * (1.0 - 0.5 * t * t);
            (Vec3::new(t * length, radius * rng.range(0.0, 0.35), rng.signed() * 130.0), radius)
        })
        .collect();
    // Storeys rise from the middle, each narrower than the one below.
    for storey in 1..=(build * 3.0).round() as i32 {
        for _ in 0..(4 - storey).max(1) {
            let across = length * 0.5 / storey as f32;
            let radius = rng.range(75.0, 115.0);
            body.push((Vec3::new(rng.signed() * across, 85.0 * storey as f32 + rng.unit() * 40.0, rng.signed() * 60.0), radius));
        }
    }
    // Each with its brood of smaller billows, and a sphere around them all.
    let broods: Vec<(Vec3, f32, Vec<Hump>)> = body
        .iter()
        .map(|&(middle, size)| {
            let mut humps = vec![(middle, size)];
            let mut parents = humps.clone();
            for (children, low, high) in [(8, 0.35, 0.62), (5, 0.3, 0.6)] {
                let mut young = Vec::new();
                for (center, radius) in parents {
                    for _ in 0..children {
                        let mut direction = rng.direction();
                        direction.y = direction.y.abs() * 1.2 + rng.range(-0.1, 0.35);
                        let out = direction.normalized_or(Vec3::new(0.0, 1.0, 0.0));
                        young.push((center + out * (radius * 0.88), radius * rng.range(low, high)));
                    }
                }
                humps.extend(&young);
                parents = young;
            }
            let reach = humps.iter().map(|(center, radius)| (*center - middle).length() + radius).fold(0.0, f32::max);
            (middle, reach, humps)
        })
        .collect();
    let shift = Vec3::new(seed as f32 * 7.3, 0.0, 11.0);
    let distance = |p: Vec3| {
        // Turbulence bends the billows out of round.
        let q = p + Vec3::new(fbm3((p + shift) / 70.0, 2, 11), fbm3((p + shift) / 70.0, 2, 12), fbm3((p + shift) / 70.0, 2, 13)) * 26.0;
        const FILLET: f32 = 9.0;
        let heap = broods.iter().fold(f32::MAX, |sum, (middle, reach, humps)| {
            if (q - *middle).length() - reach > sum + FILLET {
                return sum;
            }
            humps.iter().fold(sum, |sum, &one| blend(sum, hump(q, one), FILLET))
        });
        let floor = 12.0 * fbm2(p.x / 80.0 + shift.x, p.z / 80.0, 3, 5) - p.y;
        -blend(-heap, -floor, 16.0)
    };
    // Only the great shapes, for shading that doesn't follow every bump.
    let broad = |p: Vec3| (-p.y).max(body.iter().fold(f32::MAX, |sum, &one| blend(sum, hump(p, one), 90.0)));
    const SPACING: f32 = 13.0;
    let Ok(shell) = sample_shell(|p| Ok::<f32, Infallible>(distance(p) * 0.7), SPACING * 64.0, Vec3::new(0.0, 200.0, 0.0), SPACING);
    let top = shell.iter().map(|(p, _)| p.y).fold(1.0, f32::max);
    let mut puffs = Vec::with_capacity(shell.len() * 2);
    for (p, normal) in shell {
        let slope = |axis: Vec3| broad(p + axis * 12.0) - broad(p - axis * 12.0);
        let soft = Vec3::new(slope(Vec3::new(1.0, 0.0, 0.0)), slope(Vec3::new(0.0, 1.0, 0.0)), slope(Vec3::new(0.0, 0.0, 1.0)));
        let soft = soft.normalized_or(normal);
        let facing = (normal * 0.6 + soft * 0.4).normalized_or(normal);
        // Creases between billows see less of the sky, and so does the bottom.
        let crease = [16.0, 45.0, 110.0].iter().map(|&reach| (distance(p + normal * reach) / reach).clamp(0.0, 1.0)).sum::<f32>() / 3.0;
        let height = smoothstep(-0.05, 0.7, p.y / top);
        let open = (0.22 + 0.78 * crease) * (0.4 + 0.6 * height);
        let jitter = Vec3::new(rng.signed(), rng.signed(), rng.signed()) * (SPACING * 0.35);
        // Some stretches of the surface are firm, others are fraying.
        let fray = smoothstep(-0.25, 0.35, fbm3((p + shift) / 85.0, 3, 41));
        puffs.push(puff(p + jitter - normal * 5.0, facing, SPACING * rng.range(1.1, 1.75), 0.92 - 0.35 * fray, [0.05 + 0.2 * fray, open, 0.0]));
        // Backing, so that the sky doesn't show through the middle.
        if rng.unit() < 0.14 {
            puffs.push(puff(p - normal * 36.0, facing, SPACING * 3.2, 1.0, [0.0, open * 0.85, 0.0]));
        }
        // Rags of vapour around the outside.
        if rng.unit() < 0.12 + 0.55 * fray {
            let away = rng.unit() * rng.unit() * (14.0 + 48.0 * fray);
            let out = p + jitter * 2.5 + Vec3::new(normal.x, normal.y * 0.6, normal.z) * away;
            let faint = rng.range(0.25, 0.6) * (1.0 - away / 90.0);
            puffs.push(puff(out, facing, SPACING * rng.range(0.6, 1.4), faint, [0.12 + 0.38 * height, (open * 1.2).min(1.0), 0.0]));
        }
    }
    let (low, high) = puffs.iter().fold((Vec3::ZERO, Vec3::ZERO), |(low, high), puff| (low.min(puff.position), high.max(puff.position)));
    let body = Body::sample(low, high, 25.0, distance);
    let mut filling = Vec::new();
    const GAP: f32 = 23.0;
    let steps = |low: f32, high: f32| (low / GAP) as i32..=(high / GAP) as i32;
    for (x, y, z) in steps(low.x, high.x).flat_map(|x| steps(low.y, high.y).flat_map(move |y| steps(low.z, high.z).map(move |z| (x, y, z)))) {
        let jitter = Vec3::new(rng.signed(), rng.signed(), rng.signed()) * 0.45;
        let p = (Vec3::new(x as f32, y as f32, z as f32) + jitter) * GAP;
        let depth = -body.distance(p);
        // Denser and thinner stretches, or it would be a plain wall of white.
        let dense = smoothstep(-0.45, 0.3, fbm3((p + shift) / 60.0, 2, 43));
        if depth < 16.0 || rng.unit() > 0.35 + 0.65 * dense {
            continue;
        }
        let up = Vec3::new(rng.signed() * 0.6, 1.0, rng.signed() * 0.6).normalized_or(Vec3::new(0.0, 1.0, 0.0));
        let open = (0.35 + 0.65 * smoothstep(-0.05, 0.8, p.y / top)) * (1.0 - 0.35 * smoothstep(20.0, 90.0, depth));
        filling.push(puff(p, up, GAP * rng.range(0.55, 1.15), 0.3 + 0.45 * dense, [0.2, open, 0.0]));
    }
    (puffs, filling, body)
}

/// Ripples: rows across the wind, which blows along x, torn into small tufts.
fn mackerel(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed ^ 0xC0_0002);
    let shift = seed as f32 * 3.7;
    let mut puffs = Vec::new();
    const ROW: f32 = 92.0;
    const STEP: f32 = 17.0;
    for i in -14..=14 {
        for j in -76..=76 {
            let (u, v) = (i as f32 * ROW, j as f32 * STEP);
            let x = u + 210.0 * fbm2(u / 900.0 + shift, v / 700.0, 3, 21) + 34.0 * fbm2(u / 90.0, v / 95.0, 2, 24);
            let z = v + 120.0 * fbm2(u / 700.0, v / 700.0 + shift, 2, 22);
            let out = (x * x + z * z).sqrt() / 1300.0;
            let field = smoothstep(0.0, 0.7, 0.85 - out + 1.2 * fbm2(x / 520.0 + shift, z / 520.0, 3, 23));
            let tuft = smoothstep(-0.3, 0.45, fbm2(x / 75.0, z / 62.0 + shift, 2, 25));
            let size = field * tuft;
            if size < 0.06 {
                continue;
            }
            for _ in 0..3 {
                let side = rng.direction();
                let offset = Vec3::new(side.x * 26.0, side.y * 9.0, side.z * 18.0) * (0.4 + 0.6 * size);
                let normal = Vec3::new(side.x, side.y * 0.5 + 0.3, side.z * 0.5).normalized_or(side);
                let radius = rng.range(16.0, 40.0) * (0.55 + 0.45 * size);
                puffs.push(puff(Vec3::new(x, 0.0, z) + offset, normal, radius, 0.3 * size, [0.35, 0.8 + 0.2 * side.y, 0.35]));
            }
        }
    }
    puffs
}

/// Combed streaks of falling ice, along x.
fn cirrus(seed: u64) -> Vec<SourceSurfel> {
    let mut rng = Rng::new(seed ^ 0xC0_0003);
    let shift = seed as f32 * 5.1;
    let mut puffs = Vec::new();
    for _ in 0..44 {
        let start = Vec3::new(rng.signed() * 1100.0, rng.signed() * 60.0, rng.signed() * 1000.0);
        let length = rng.range(1200.0, 3200.0);
        let hook = rng.range(100.0, 520.0);
        let strength = rng.range(0.35, 1.0);
        let at = |t: f32| {
            let x = start.x + (t - 0.5) * length;
            let wave = 150.0 * fbm2(x / 1100.0 + shift, start.z / 700.0, 3, 31);
            Vec3::new(x, start.y - 160.0 * t * t, start.z + wave + hook * t * t)
        };
        let steps = (length / 26.0) as usize;
        for step in 0..steps {
            let t = (step as f32 + rng.unit()) / steps as f32;
            let along = (at(t + 0.01) - at(t - 0.01)).normalized_or(Vec3::new(1.0, 0.0, 0.0));
            // Strands fray towards the tail.
            let spread = 20.0 + 110.0 * t;
            let p = at(t) + Vec3::new(0.0, rng.signed() * 20.0, rng.signed() * rng.unit() * spread);
            let body = smoothstep(0.0, 0.3, t) * (1.0 - smoothstep(0.45, 1.0, t));
            let gaps = smoothstep(-0.5, 0.4, fbm2(p.x / 1100.0, p.z / 60.0 + shift, 2, 32));
            let opacity = 0.2 * strength * body * gaps;
            if opacity < 0.015 {
                continue;
            }
            puffs.push(SourceSurfel {
                tangent: along,
                aspect: rng.range(0.07, 0.16),
                ..puff(p, Vec3::new(0.0, 1.0, 0.0), rng.range(130.0, 240.0), opacity, [1.0, 1.0, 1.0])
            });
        }
    }
    puffs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes() -> Shapes {
        Shapes { roots: [vec![1, 2, 3], vec![4], vec![5, 6]], insides: Vec::new() }
    }

    fn sky(cloudiness: f32, time: f32, eye: Vec3) -> Vec<Instance> {
        drifting(&shapes(), &Environment { cloudiness, time, ..Environment::default() }, eye)
    }

    fn amount(clouds: &[Instance]) -> f32 {
        clouds.iter().map(|cloud| cloud.scale * cloud.scale).sum()
    }

    #[test]
    fn a_clear_sky_is_empty_and_more_cover_means_more_cloud() {
        for time in [0.0, 100.0, 900.0, 5000.0] {
            assert!(sky(0.0, time, Vec3::ZERO).is_empty());
            let amounts = [0.1, 0.4, 0.7, 1.0].map(|cover| amount(&sky(cover, time, Vec3::ZERO)));
            assert!(amounts.windows(2).all(|pair| pair[0] < pair[1]), "{amounts:?} at {time}");
        }
    }

    #[test]
    fn there_is_always_room_for_every_cloud() {
        for step in 0..40 {
            let clouds = sky(1.0, step as f32 * 77.0, Vec3::new(step as f32 * 300.0, 50.0, 0.0));
            assert!(clouds.len() <= MAX_CLOUDS);
            assert!(clouds.windows(2).all(|pair| pair[0].seed < pair[1].seed), "seeds must be unique and in order");
        }
    }

    #[test]
    fn clouds_drift_without_jumps_and_only_wrap_when_they_are_gone() {
        assert_eq!(sky(0.55, 321.0, Vec3::ZERO), sky(0.55, 321.0, Vec3::ZERO));
        let step = 0.1;
        let mut before = sky(0.55, 50.0, Vec3::ZERO);
        for index in 1..4000 {
            // The camera flies as well: that must not move them either.
            let eye = Vec3::new(index as f32 * 3.0, 100.0, index as f32 * -2.0);
            let now = sky(0.55, 50.0 + index as f32 * step, eye);
            let find = |list: &[Instance], seed: u32| list.binary_search_by_key(&seed, |cloud| cloud.seed).ok().map(|at| list[at]);
            for cloud in now.iter().chain(&before) {
                let (old, new) = (find(&before, cloud.seed), find(&now, cloud.seed));
                let (Some(old), Some(new)) = (old, new) else {
                    let opacity = cloud.flags >> Instance::SHAKE_SHIFT;
                    assert!(cloud.scale < 0.06 && opacity < 10, "a cloud of size {} came from nowhere", cloud.scale);
                    continue;
                };
                assert!((old.scale - new.scale).abs() < 0.03);
                let moved = (old.position[0] - new.position[0]).hypot(old.position[2] - new.position[2]);
                assert!(moved < 1.5, "a cloud of size {} jumped {moved} m", new.scale);
            }
            before = now;
        }
    }

    #[test]
    fn shapes_are_light_and_the_heaps_have_flat_bottoms() {
        for Cloud { sheet, shell: asset, filling, body } in assets(7) {
            assert!((400..60_000).contains(&asset.source_count), "{}: {}", asset.name, asset.source_count);
            if sheet == 0 {
                let root = asset.nodes[0];
                assert!(root.origin[1] > -60.0 && root.bound_radius < 900.0);
                let filling = filling.unwrap();
                assert!((100..60_000).contains(&filling.source_count), "{}", filling.source_count);
                assert!(body.distance(Vec3::new(0.0, 60.0, 0.0)) < -10.0 && body.distance(Vec3::new(0.0, -60.0, 0.0)) > 20.0);
            }
        }
    }
}
