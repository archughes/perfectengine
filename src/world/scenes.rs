//! Scene assembly: which assets exist, where they stand, and where to look.

use std::time::Instant;

use crate::geometry::implicit::Vec3;
use crate::graphics::surfel_renderer::RenderSurfel;
use super::asset::{ClusterNode, Material, PackedSurfel, SourceSurfel, SurfelAsset};
use super::camera::Camera;
use super::noise::Rng;
use super::scatter::{plant, Instance, Palette};
use super::terrain::Terrain;
use super::tree::{Skeleton, Species};
use super::{parallel_map, props};

/// Where one asset lives inside the shared buffers.
#[derive(Clone, Debug)]
pub struct AssetSlot {
    pub name: String,
    pub root: u32,
    pub node_capacity: usize,
    pub surfel_offset: u32,
    pub surfel_capacity: usize,
    pub source_count: usize,
    pub depth: usize,
}

/// CPU-side scene, ready for upload. Node offsets are absolute.
pub struct World {
    pub name: String,
    pub terrain: Terrain,
    pub nodes: Vec<ClusterNode>,
    pub surfels: Vec<PackedSurfel>,
    pub assets: Vec<AssetSlot>,
    pub instances: Vec<Instance>,
    pub camera: Camera,
    pub grass_distance: f32,
    /// Centres of the lantern flames.
    pub lanterns: Vec<Vec3>,
    /// A tree that can be regrown at any age, and the asset slot it occupies.
    pub growth: Option<(Skeleton, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scene {
    /// The full island: forest, sea, ruin, lanterns, and one teapot.
    Island,
    /// A single species on a plain, for inspection.
    Specimen(Species),
    /// One oak growing from a sapling.
    Growth,
    /// An endless orchard: this many instances of full-detail trees.
    Stress(usize),
}

impl Scene {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "island" => Ok(Self::Island),
            "grow" => Ok(Self::Growth),
            _ => {
                if let Some(count) = text.strip_prefix("stress:") {
                    return count
                        .parse()
                        .ok()
                        .filter(|count| (1..=4_000_000).contains(count))
                        .map(Self::Stress)
                        .ok_or_else(|| "stress:N needs N between 1 and 4000000".to_owned());
                }
                Species::parse(text).map(Self::Specimen).ok_or_else(|| {
                    let species: Vec<_> = Species::ALL.iter().map(|s| s.name()).collect();
                    format!("Unknown scene '{text}'. Use island, grow, stress:N, or a species: {}.", species.join(", "))
                })
            }
        }
    }
}

impl World {
    fn new(name: &str, terrain: Terrain, camera: Camera) -> Self {
        Self {
            name: name.to_owned(),
            terrain,
            nodes: Vec::new(),
            surfels: Vec::new(),
            assets: Vec::new(),
            instances: Vec::new(),
            camera,
            grass_distance: 85.0,
            lanterns: Vec::new(),
            growth: None,
        }
    }

    /// Appends an asset and returns its root cluster index.
    pub fn add_asset(&mut self, asset: &SurfelAsset) -> u32 {
        let root = self.nodes.len() as u32;
        let surfel_offset = self.surfels.len() as u32;
        self.nodes.extend(rebase(&asset.nodes, root, surfel_offset));
        self.surfels.extend_from_slice(&asset.surfels);
        self.assets.push(AssetSlot {
            name: asset.name.clone(),
            root,
            node_capacity: asset.nodes.len(),
            surfel_offset,
            surfel_capacity: asset.surfels.len(),
            source_count: asset.source_count,
            depth: asset.depth,
        });
        root
    }

    /// Source surfels a brute-force renderer would have to draw every frame.
    pub fn virtual_surfels(&self) -> u64 {
        let mut by_root: Vec<(u32, u64)> =
            self.assets.iter().map(|a| (a.root, a.source_count as u64)).collect();
        by_root.sort_unstable();
        self.instances
            .iter()
            .filter_map(|instance| {
                by_root.binary_search_by_key(&instance.root, |entry| entry.0).ok()
            })
            .map(|index| by_root[index].1)
            .sum()
    }

    /// The point lights around a camera: nearest lanterns first, then
    /// fireflies wandering over whatever meadow surrounds the viewer.
    /// Positive intensities are flames, negative ones fireflies.
    pub fn lights(&self, camera: &Camera, time: f32) -> Vec<[f32; 4]> {
        let distance = |p: &Vec3| (*p - camera.position).length();
        let mut lanterns = self.lanterns.clone();
        lanterns.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        let mut lights: Vec<[f32; 4]> = lanterns
            .iter()
            .take(16)
            .enumerate()
            .map(|(index, p)| {
                let t = time * 7.0 + index as f32 * 19.0;
                let flicker = 1.0 + 0.07 * (t.sin() + (t * 2.3).sin() * 0.6);
                [p.x, p.y, p.z, flicker]
            })
            .collect();
        const CELL: f32 = 7.0;
        let (cx, cz) = ((camera.position.x / CELL).floor() as i32, (camera.position.z / CELL).floor() as i32);
        for (dx, dz) in (-3..=3).flat_map(|dz| (-3..=3).map(move |dx| (dx, dz))) {
            let mut rng = Rng::new(super::noise::hash3(cx + dx, 0, cz + dz, 0xF1E5) as u64);
            let mut wander = |rate: f32| (time * rate * rng.range(0.6, 1.4) + rng.unit() * 6.28).sin();
            let x = (cx + dx) as f32 * CELL + CELL * (0.5 + 0.45 * wander(0.23));
            let z = (cz + dz) as f32 * CELL + CELL * (0.5 + 0.45 * wander(0.19));
            let hover = 0.75 + 0.45 * wander(0.5);
            let pulse = wander(1.7);
            // Meadow only, and never more than the uniform block can hold.
            if self.terrain.map(x, z)[3] > 0.35 && pulse > -0.4 && lights.len() < super::renderer::MAX_LIGHTS {
                lights.push([x, self.terrain.height(x, z) + hover, z, -(pulse + 0.4)]);
            }
        }
        lights
    }

    pub fn build(scene: &Scene, seed: u64) -> Result<Self, String> {
        let started = Instant::now();
        let world = match scene {
            Scene::Island => Self::island(seed)?,
            Scene::Specimen(species) => Self::specimen(*species, seed),
            Scene::Growth => Self::growth(seed),
            Scene::Stress(count) => Self::stress(*count, seed),
        };
        println!(
            "WORLD '{}': {} assets, {} clusters, {} stored surfels ({:.1} MiB), {} instances, {:.3} billion virtual surfels, built in {:.2}s",
            world.name,
            world.assets.len(),
            world.nodes.len(),
            world.surfels.len(),
            (std::mem::size_of_val(&world.nodes[..]) + std::mem::size_of_val(&world.surfels[..])) as f64 / (1 << 20) as f64,
            world.instances.len(),
            world.virtual_surfels() as f64 / 1.0e9,
            started.elapsed().as_secs_f64(),
        );
        for asset in &world.assets {
            println!("  {:<12} {:>9} surfels, {:>6} clusters", asset.name, asset.source_count, asset.node_capacity);
        }
        Ok(world)
    }

    fn island(seed: u64) -> Result<Self, String> {
        enum Job {
            Terrain,
            Tree(Species, u64),
            Rock(u64),
            Ruin,
            Lantern,
            Teapot,
        }
        enum Made {
            Terrain(Box<Terrain>),
            Asset(SurfelAsset),
        }
        let mut jobs = vec![Job::Terrain, Job::Teapot, Job::Ruin, Job::Lantern];
        for (species, variants) in [
            (Species::Oak, 3), (Species::Spruce, 2), (Species::Birch, 2), (Species::Willow, 1),
            (Species::Cherry, 2), (Species::Snag, 1), (Species::Bush, 2),
        ] {
            jobs.extend((0..variants).map(|variant| Job::Tree(species, seed * 31 + variant)));
        }
        jobs.extend((0..4).map(|variant| Job::Rock(seed * 17 + variant)));
        let made = parallel_map(&jobs, |job| -> Result<Made, String> {
            Ok(match job {
                Job::Terrain => Made::Terrain(Box::new(Terrain::generate(seed, 1024, 2048.0))),
                Job::Tree(species, seed) => Made::Asset(SurfelAsset::build(species.name(), Skeleton::grow(*species, *seed).skin())),
                Job::Rock(seed) => Made::Asset(SurfelAsset::build("rock", props::rock(*seed, 45_000))),
                Job::Ruin => Made::Asset(SurfelAsset::build("ruin", props::ruin(seed)?)),
                Job::Lantern => Made::Asset(SurfelAsset::build("lantern", props::lantern())),
                Job::Teapot => Made::Asset(SurfelAsset::build("teapot", teapot())),
            })
        });

        let mut terrain = None;
        let mut assets = Vec::new();
        for item in made {
            match item? {
                Made::Terrain(built) => terrain = Some(*built),
                Made::Asset(asset) => assets.push(asset),
            }
        }
        let terrain = terrain.expect("the job list always contains the terrain");
        let glade = terrain.find_glade(seed);
        let mut world = Self::new("island", terrain, Camera::looking_at(Vec3::ZERO, glade, 62.0));
        let mut palette = Palette::default();
        let mut landmark = std::collections::HashMap::new();
        for asset in assets.iter().filter(|asset| !asset.is_empty()) {
            let root = world.add_asset(asset);
            match asset.name.as_str() {
                "oak" => palette.oak.push(root),
                "birch" => palette.birch.push(root),
                "spruce" => palette.spruce.push(root),
                "willow" => palette.willow.push(root),
                "cherry" => palette.cherry.push(root),
                "snag" => palette.snag.push(root),
                "bush" => palette.bush.push(root),
                "rock" => palette.rock.push(root),
                name => {
                    landmark.insert(name.to_owned(), root);
                }
            }
        }
        world.instances = plant(&world.terrain, &palette, seed, 4.4, (glade, 24.0));

        // Downhill from the glade is the view worth framing.
        let (_, gx, gz) = world.terrain.sample(glade.x, glade.z);
        let downhill = (-gz).atan2(-gx);
        let stand = |world: &Self, angle: f32, distance: f32| {
            let (x, z) = (glade.x + angle.cos() * distance, glade.z + angle.sin() * distance);
            Vec3::new(x, world.terrain.height(x, z), z)
        };
        let mut rng = Rng::new(seed ^ 0x1A4D);
        let hero = stand(&world, downhill + 0.35, 9.0);
        world.instances.push(Instance::new(hero - Vec3::new(0.0, 0.2, 0.0), 1.0, 1.1, palette.oak[0], 5));
        if let Some(&root) = landmark.get("ruin") {
            let at = stand(&world, downhill - 0.75, 17.0);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.5, 0.0), 0.9 - downhill, 1.0, root, 1));
        }
        if let Some(&root) = landmark.get("teapot") {
            let at = stand(&world, downhill - 0.1, 15.0);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.12, 0.0), 0.6, 1.0, root, 2));
        }
        if let Some(&root) = landmark.get("lantern") {
            for index in 0..9 {
                let at = stand(&world, downhill + index as f32 * 0.7 + rng.signed() * 0.2, 7.0 + 9.0 * rng.unit());
                world.instances.push(Instance::new(at, rng.unit() * 6.0, 1.0, root, index));
                world.lanterns.push(at + Vec3::new(0.0, 0.9, 0.0));
            }
        }
        let eye = stand(&world, downhill + 3.0, 14.0) + Vec3::new(0.0, 2.2, 0.0);
        let target = stand(&world, downhill, 26.0) + Vec3::new(0.0, 4.2, 0.0);
        world.camera = Camera::looking_at(eye, target, 62.0);
        Ok(world)
    }

    fn specimen(species: Species, seed: u64) -> Self {
        let skeleton = Skeleton::grow(species, seed);
        let height = skeleton.height();
        let eye = Vec3::new(height * 0.35, 1.6 + height * 0.12, height * 1.12);
        let camera = Camera::looking_at(eye, Vec3::new(0.0, height * 0.47, 0.0), 58.0);
        let mut world = Self::new(species.name(), Terrain::flat(256, 512.0, 6.0), camera);
        world.camera.position.y += 6.0;
        let root = world.add_asset(&SurfelAsset::build(species.name(), skeleton.skin()));
        world.instances.push(Instance::new(Vec3::new(0.0, 5.95, 0.0), 0.0, 1.0, root, 4));
        world
    }

    fn growth(seed: u64) -> Self {
        let skeleton = Skeleton::grow(Species::Oak, seed);
        let mut world = Self::specimen(Species::Oak, seed);
        world.name = "grow".to_owned();
        world.growth = Some((skeleton, 0));
        world
    }

    /// Replaces an asset in place; used by the growth animation. Returns the
    /// rebased nodes and surfels, or None if they do not fit the slot.
    pub fn rebase_into(slot: &AssetSlot, asset: &SurfelAsset) -> Option<(Vec<ClusterNode>, Vec<PackedSurfel>)> {
        (asset.nodes.len() <= slot.node_capacity && asset.surfels.len() <= slot.surfel_capacity)
            .then(|| (rebase(&asset.nodes, slot.root, slot.surfel_offset).collect(), asset.surfels.clone()))
    }

    fn stress(count: usize, seed: u64) -> Self {
        let species = [Species::Oak, Species::Spruce, Species::Birch, Species::Cherry];
        let assets = parallel_map(&species, |&species| {
            SurfelAsset::build(species.name(), Skeleton::grow(species, seed).skin())
        });
        let spacing = 9.0;
        let side = (count as f32).sqrt().ceil() as usize;
        // The root grid must cover the orchard with power-of-two tiles.
        let size = ((side as f32 * spacing * 1.1) as u32).next_power_of_two().clamp(1024, 32_768) as f32;
        let camera = Camera::looking_at(Vec3::new(0.0, 32.0, 0.0), Vec3::new(60.0, 14.0, -90.0), 62.0);
        let mut world = Self::new("stress", Terrain::flat(1024, size, 6.0), camera);
        let roots: Vec<u32> = assets.iter().map(|asset| world.add_asset(asset)).collect();
        let mut rng = Rng::new(seed);
        world.instances = (0..count)
            .map(|index| {
                let x = ((index % side) as f32 - side as f32 * 0.5 + rng.signed() * 0.35) * spacing;
                let z = ((index / side) as f32 - side as f32 * 0.5 + rng.signed() * 0.35) * spacing;
                Instance::new(
                    Vec3::new(x, 5.9, z),
                    rng.unit() * std::f32::consts::TAU,
                    rng.range(0.7, 1.2),
                    roots[rng.index(roots.len())],
                    rng.next_u64() as u32,
                )
            })
            .collect();
        world
    }
}

fn rebase(nodes: &[ClusterNode], root: u32, surfel_offset: u32) -> impl Iterator<Item = ClusterNode> + '_ {
    nodes.iter().map(move |node| ClusterNode {
        surfel_offset: node.surfel_offset + surfel_offset,
        child_offset: node.child_offset + root,
        ..*node
    })
}

/// The project's original MSH teapot, standing in the woods where it belongs.
fn teapot() -> Vec<SourceSurfel> {
    if !std::path::Path::new("mesh_output.msh").exists() {
        eprintln!("mesh_output.msh not found in the working directory; the island will have no teapot.");
        return Vec::new();
    }
    let (surfels, _) = async_std::task::block_on(crate::helpers::model_helper::load_msh_file_as_surfels(1));
    // The legacy loader poses the pot for a camera looking down -z with its
    // spout axis tilted; stand it upright again.
    let upright: Vec<RenderSurfel> = surfels
        .into_iter()
        .map(|mut surfel| {
            let undo = |x: f32, y: f32, z: f32| {
                crate::graphics::operations::Operations::rotate((x, y, z), (-4.5 - std::f32::consts::FRAC_PI_2, 0.0, 0.0))
            };
            let p = undo(surfel.position.x, surfel.position.y, surfel.position.z);
            let n = undo(surfel.normal.x, surfel.normal.y, surfel.normal.z);
            (surfel.position.x, surfel.position.y, surfel.position.z) = p;
            (surfel.normal.x, surfel.normal.y, surfel.normal.z) = n;
            surfel
        })
        .collect();
    let mut source = SurfelAsset::import_render_surfels(&upright, 2.6, Material::Solid);
    // MSH windings are not guaranteed outward, so never cull or trust them:
    // orient every normal away from the pot's axis.
    for surfel in &mut source {
        surfel.closed = false;
        surfel.radius = surfel.radius.max(0.014);
        let outward = surfel.position - Vec3::new(0.0, 1.0, 0.0);
        if surfel.normal.dot(outward) < 0.0 {
            surfel.normal = -surfel.normal;
        }
    }
    source
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_names_parse() {
        assert_eq!(Scene::parse("island").unwrap(), Scene::Island);
        assert_eq!(Scene::parse("willow").unwrap(), Scene::Specimen(Species::Willow));
        assert_eq!(Scene::parse("stress:1000").unwrap(), Scene::Stress(1000));
        assert!(Scene::parse("stress:0").is_err());
        assert!(Scene::parse("moon").is_err());
    }

    #[test]
    fn rebased_offsets_stay_inside_their_slot_and_count_virtual_surfels() {
        let mut world = World::new("t", Terrain::flat(64, 256.0, 0.0), Camera::looking_at(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), 60.0));
        let first = world.add_asset(&SurfelAsset::build("a", props::rock(1, 900)));
        let second = world.add_asset(&SurfelAsset::build("b", props::rock(2, 700)));
        for slot in &world.assets {
            let nodes = &world.nodes[slot.root as usize..slot.root as usize + slot.node_capacity];
            for node in nodes {
                assert!(node.surfel_offset >= slot.surfel_offset);
                assert!(node.surfel_offset as usize + node.surfel_count() <= slot.surfel_offset as usize + slot.surfel_capacity);
                if node.child_count() > 0 {
                    assert!(node.child_offset > slot.root);
                }
            }
        }
        world.instances = vec![
            Instance::new(Vec3::ZERO, 0.0, 1.0, first, 0),
            Instance::new(Vec3::ZERO, 0.0, 1.0, second, 0),
            Instance::new(Vec3::ZERO, 0.0, 1.0, second, 0),
        ];
        assert_eq!(world.virtual_surfels(), 900 + 700 * 2);
    }
}
