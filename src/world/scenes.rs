//! Scene assembly: which assets exist, where they stand, and where to look.

use std::time::Instant;

use crate::geometry::implicit::Vec3;
use crate::graphics::surfel_renderer::RenderSurfel;
use super::boat::Boat;
use super::asset::{ClusterNode, Material, PackedSurfel, SourceSurfel, SurfelAsset};
use super::cache::{file_hash, keep};
use super::camera::Camera;
use super::clouds;
use super::heavens;
use super::collide::{Colliders, Limb, Shape};
use super::hero::{self, Hero, Tea};
use super::noise::Rng;
use super::sandbox::Kit;
use super::scatter::{dress_shore, plant, Instance, Palette};
use super::sunder::{Sunder, CAP_SURFELS, MAX_CAPS, MAX_CUTS};
use super::terrain::Terrain;
use super::tree::{Skeleton, Species};
use super::wildlife::Wildlife;
use super::{parallel_map, props, tidepool};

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
    /// `Instance` flags every copy of this asset carries.
    pub flags: u32,
}

/// CPU-side scene, ready for upload. Node offsets are absolute.
pub struct World {
    pub name: String,
    pub terrain: Terrain,
    pub nodes: Vec<ClusterNode>,
    pub surfels: Vec<PackedSurfel>,
    pub assets: Vec<AssetSlot>,
    /// The scenery. Whatever moves is handed to the renderer every frame.
    pub instances: Vec<Instance>,
    /// What the sky is put together from. The renderer places the clouds.
    pub clouds: clouds::Shapes,
    /// Stars, moon and planets.
    pub heavens: heavens::Bodies,
    pub hero: Hero,
    pub wildlife: Wildlife,
    /// The rowing boat on the beach, where it lies to begin with.
    pub boat: Option<Boat>,
    /// The spade, the bucket and what castles are made of.
    pub kit: Option<Kit>,
    /// Where tea is served.
    pub tea: Option<Tea>,
    /// Room for cut records among the nodes, and for cross-sections.
    pub cut_base: u32,
    pub cap_slots: Vec<AssetSlot>,
    pub colliders: Colliders,
    /// Where the character starts, and the yaw it faces.
    pub start: (Vec3, f32),
    pub camera: Camera,
    pub grass_distance: f32,
    /// Centres of the lantern flames, and the instance each belongs to.
    pub lanterns: Vec<(Vec3, u32)>,
    /// The tea pavilion's instance.
    pub pavilion: Option<u32>,
    /// Things near the start worth testing a sword on: a tree, then a rock.
    pub dummies: Vec<Vec3>,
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
            clouds: clouds::Shapes::default(),
            heavens: heavens::Bodies::default(),
            hero: Hero::new([0; hero::PARTS]),
            wildlife: Wildlife::default(),
            boat: None,
            kit: None,
            tea: None,
            cut_base: 0,
            cap_slots: Vec::new(),
            colliders: Colliders::default(),
            start: (camera.position, camera.yaw),
            camera,
            grass_distance: 85.0,
            lanterns: Vec::new(),
            pavilion: None,
            dummies: Vec::new(),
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
            flags: if asset.name == "cherry" {
                Instance::LEAFY | Instance::BLOSSOM
            } else if Species::parse(&asset.name).is_some_and(Species::is_deciduous) {
                Instance::LEAFY
            } else {
                0
            },
        });
        root
    }

    /// Sets room aside for an asset that is filled in later.
    pub fn reserve(&mut self, name: &str, node_capacity: usize, surfel_capacity: usize) -> AssetSlot {
        let (root, surfel_offset) = (self.nodes.len() as u32, self.surfels.len() as u32);
        self.nodes.resize(self.nodes.len() + node_capacity, ClusterNode::default());
        self.surfels.resize(self.surfels.len() + surfel_capacity, PackedSurfel([0; 4]));
        AssetSlot { name: name.to_owned(), root, node_capacity, surfel_offset, surfel_capacity, source_count: 0, depth: 6, flags: 0 }
    }

    /// Completes a scene once its scenery stands: sorts out colliders and adds
    /// the character and the clouds.
    fn populate(&mut self, seed: u64) {
        let flags: std::collections::HashMap<u32, u32> = self.assets.iter().map(|asset| (asset.root, asset.flags)).collect();
        for instance in &mut self.instances {
            instance.flags |= flags.get(&instance.root).copied().unwrap_or(0);
        }
        self.colliders.place(&self.instances, self.terrain.size);
        let parts: Vec<usize> = (0..hero::PARTS).collect();
        let parts = parallel_map(&parts, |&part| {
            keep(&format!("hero-{part}"), || {
                let (name, surfels) = hero::build_part(part);
                SurfelAsset::build(name, surfels)
            })
        });
        let pot = self.tea.map_or(0, |tea| tea.pot);
        let roots: Vec<u32> = parts.iter().map(|part| if part.is_empty() { pot } else { self.add_asset(part) }).collect();
        self.hero = Hero::new(std::array::from_fn(|part| roots[part]));
        for cloud in clouds::assets(seed) {
            let root = self.add_asset(&cloud.shell);
            let filling = cloud.filling.map(|filling| self.add_asset(&filling));
            self.clouds.roots[cloud.sheet].push(root);
            self.clouds.insides.push((root, filling, cloud.body));
        }
        self.heavens.0 = heavens::assets(seed).iter().map(|asset| self.add_asset(asset)).collect();
        let (mut position, yaw) = self.start;
        position.y = self.terrain.surface(position.x, position.z).0;
        self.start = (position, yaw);
        for index in 0..MAX_CAPS {
            let (root, surfel_offset) = (self.nodes.len() as u32, self.surfels.len() as u32);
            let (node_capacity, surfel_capacity) = (CAP_SURFELS / 24, CAP_SURFELS * 2);
            self.nodes.resize(self.nodes.len() + node_capacity, ClusterNode::default());
            self.surfels.resize(self.surfels.len() + surfel_capacity, PackedSurfel([0; 4]));
            self.cap_slots.push(AssetSlot {
                name: format!("cap {index}"), root, node_capacity, surfel_offset, surfel_capacity,
                source_count: 0, depth: 4, flags: 0,
            });
        }
        self.cut_base = self.nodes.len() as u32;
        self.nodes.resize(self.nodes.len() + MAX_CUTS, ClusterNode::default());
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
    /// `heart` is the glow the character carries, if there is one, and
    /// `sunder` knows which lanterns are still in one piece.
    pub fn lights(&self, camera: &Camera, time: f32, heart: Option<(Vec3, f32)>, sunder: Option<&Sunder>) -> Vec<[f32; 4]> {
        let distance = |p: &Vec3| (*p - camera.position).length();
        let mut lanterns: Vec<Vec3> = self
            .lanterns
            .iter()
            .filter(|(_, id)| !sunder.is_some_and(|sunder| sunder.is_cut(*id)))
            .map(|(position, _)| *position)
            .collect();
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
        lights.extend(heart.map(|(p, power)| [p.x, p.y, p.z, power * (1.0 + 0.06 * (time * 5.0).sin())]));
        const CELL: f32 = 7.0;
        let (cx, cz) = ((camera.position.x / CELL).floor() as i32, (camera.position.z / CELL).floor() as i32);
        for (dx, dz) in (-3..=3).flat_map(|dz| (-3..=3).map(move |dx| (dx, dz))) {
            let mut rng = Rng::new(super::noise::hash3(cx + dx, 0, cz + dz, 0xF1E5) as u64);
            let mut wander = |rate: f32| (time * rate * rng.range(0.6, 1.4) + rng.unit() * std::f32::consts::TAU).sin();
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
        let mut world = match scene {
            Scene::Island => Self::island(seed)?,
            Scene::Specimen(species) => Self::specimen(*species, seed),
            Scene::Growth => Self::growth(seed),
            Scene::Stress(count) => Self::stress(*count, seed),
        };
        world.populate(seed);
        if *scene == Scene::Island {
            world.wildlife = Wildlife::settle(&mut world, seed);
            world.kit = Some(Kit::unpack(&mut world));
        }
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
        let (start, yaw) = world.start;
        println!("  start at={:.2},{:.2},{:.2} facing {:.0} degrees", start.x, start.y, start.z, yaw.to_degrees());
        if let Some(tea) = world.tea {
            println!("  tea is served at={:.2},{:.2},{:.2}", tea.seat.x, tea.seat.y, tea.seat.z);
        }
        if let Some(kit) = &world.kit {
            let (at, _) = kit.waiting;
            println!("  spade and bucket at={:.2},{:.2},{:.2}", at.x, at.y, at.z);
        }
        for instance in world.instances.iter().filter(|instance| world.tea.is_some_and(|tea| tea.pot == instance.root)) {
            println!("  teapot at={:.2},{:.2},{:.2}", instance.position[0], instance.position[1], instance.position[2]);
        }
        for asset in &world.assets {
            println!("  {:<12} {:>9} surfels, {:>6} clusters", asset.name, asset.source_count, asset.node_capacity);
        }
        Ok(world)
    }

    fn island(seed: u64) -> Result<Self, String> {
        #[derive(Debug)]
        enum Job {
            Terrain,
            Tree(Species, u64),
            Rock(u64),
            Ruin,
            Lantern,
            Teapot,
            Pavilion,
            Border(u64),
            Round,
            Crag(f32, f32),
            Wrack(u64),
        }
        enum Made {
            Terrain(Box<Terrain>),
            Asset(SurfelAsset, Option<Shape>),
        }
        let mut jobs = vec![Job::Terrain, Job::Teapot, Job::Ruin, Job::Lantern, Job::Pavilion, Job::Round];
        jobs.extend((0..3).map(Job::Border));
        for (species, variants) in [
            (Species::Oak, 3), (Species::Spruce, 2), (Species::Birch, 2), (Species::Willow, 1),
            (Species::Cherry, 2), (Species::Snag, 2), (Species::Bush, 2), (Species::Ancient, 1), (Species::Beech, 2),
            (Species::Pine, 2), (Species::Maple, 2), (Species::Cypress, 1),
        ] {
            jobs.extend((0..variants).map(|variant| Job::Tree(species, seed * 31 + variant)));
        }
        jobs.extend((0..4).map(|variant| Job::Rock(seed * 17 + variant)));
        // Half width and height, in the order `Palette::crag` names them.
        jobs.extend([(1.5, 4.4), (1.9, 3.0), (2.3, 1.6), (0.85, 0.8), (0.7, 1.1)].map(|(reach, height)| Job::Crag(reach, height)));
        jobs.extend((0..3).map(Job::Wrack));
        let pot = std::sync::OnceLock::new();
        let made = parallel_map(&jobs, |job| -> Result<Made, String> {
            let name = format!("{job:?}-{seed}").replace(|c: char| !c.is_alphanumeric() && c != '.', "-");
            Ok(match job {
                Job::Terrain => Made::Terrain(Box::new(keep(&name, || Terrain::generate(seed, 1024, 2048.0)))),
                Job::Tree(species, seed) => {
                    let (asset, shape) = keep(&name, || {
                        let skeleton = Skeleton::grow(*species, *seed);
                        (SurfelAsset::build(species.name(), skeleton.skin()), Shape::tree(&skeleton))
                    });
                    Made::Asset(asset, Some(shape))
                }
                Job::Rock(seed) => {
                    let (asset, shape) = keep(&name, || {
                        let surfels = props::rock(*seed, 45_000);
                        let shape = Shape::star(&surfels, Vec3::ZERO);
                        (SurfelAsset::build("rock", surfels), shape)
                    });
                    Made::Asset(asset, Some(shape))
                }
                Job::Ruin => {
                    let field = props::ruin_field(seed).map_err(|error| format!("ruin field is invalid: {error:?}"))?;
                    Made::Asset(keep(&name, || Ok(SurfelAsset::build("ruin", props::ruin(seed)?)))?, Some(Shape::Field(field)))
                }
                Job::Lantern => {
                    let post = Limb::post(Vec3::ZERO, Vec3::new(0.0, 1.05, 0.0), 0.19);
                    Made::Asset(SurfelAsset::build("lantern", props::lantern()), Some(Shape::Limbs(vec![post])))
                }
                Job::Border(seed) => Made::Asset(keep(&name, || SurfelAsset::build("border", props::flower_border(*seed))), None),
                Job::Crag(reach, height) => {
                    let own = seed * 13 + (reach * 100.0) as u64;
                    let crag = props::Crag::new(own, *reach, *height);
                    Made::Asset(keep(&name, || SurfelAsset::build("crag", crag.skin(own, 0.018 + 0.012 * reach))), Some(Shape::Crag(crag)))
                }
                Job::Wrack(seed) => Made::Asset(keep(&name, || SurfelAsset::build("wrack", props::wrack(*seed))), None),
                Job::Round => Made::Asset(keep(&name, || SurfelAsset::build("round bed", props::flower_round(5))), None),
                Job::Pavilion => Made::Asset(
                    keep(&name, || SurfelAsset::build("pavilion", props::pavilion())),
                    Some(Shape::Boxes(props::pavilion_boxes())),
                ),
                Job::Teapot => {
                    let Some(mesh) = file_hash("mesh_output.msh") else {
                        eprintln!("mesh_output.msh not found in the working directory; the island will have no teapot.");
                        return Ok(Made::Asset(SurfelAsset::default(), None));
                    };
                    let (asset, (shape, measures)) = keep(&format!("{name}-{mesh:016x}"), || {
                        let surfels = teapot();
                        let measures = (Shape::star(&surfels, Vec3::new(0.0, 1.0, 0.0)), measure_pot(&surfels));
                        (SurfelAsset::build("teapot", surfels), measures)
                    });
                    if !asset.is_empty() {
                        let _ = pot.set(measures);
                    }
                    Made::Asset(asset, Some(shape))
                }
            })
        });

        let mut terrain = None;
        let mut assets = Vec::new();
        for item in made {
            match item? {
                Made::Terrain(built) => terrain = Some(*built),
                Made::Asset(asset, shape) => assets.push((asset, shape)),
            }
        }
        let mut terrain = terrain.expect("the job list always contains the terrain");
        let glade = terrain.find_glade(seed);
        tidepool::dig(&mut terrain, seed, glade);
        let mut world = Self::new("island", terrain, Camera::looking_at(Vec3::ZERO, glade, 62.0));
        let mut palette = Palette::default();
        let mut landmark = std::collections::HashMap::new();
        let mut borders = Vec::new();
        for (asset, shape) in assets.into_iter().filter(|(asset, _)| !asset.is_empty()) {
            let root = world.add_asset(&asset);
            if let Some(shape) = shape {
                world.colliders.set_shape(root, shape);
            }
            match asset.name.as_str() {
                "oak" => palette.oak.push(root),
                "birch" => palette.birch.push(root),
                "spruce" => palette.spruce.push(root),
                "willow" => palette.willow.push(root),
                "cherry" => palette.cherry.push(root),
                "snag" => palette.snag.push(root),
                "bush" => palette.bush.push(root),
                "rock" => palette.rock.push(root),
                "pine" => palette.pine.push(root),
                "maple" => palette.maple.push(root),
                "cypress" => palette.cypress.push(root),
                "beech" => palette.beech.push(root),
                "ancient" => palette.ancient.push(root),
                "crag" => palette.crag.push(root),
                "wrack" => palette.wrack.push(root),
                "border" => borders.push(root),
                name => {
                    landmark.insert(name.to_owned(), root);
                }
            }
        }
        world.instances = plant(&world.terrain, &palette, seed, 4.4, (glade, 24.0));
        world.instances.extend(dress_shore(&world.terrain, &palette, seed));
        tidepool::dress(&mut world, seed);

        // Downhill from the glade is the view worth framing.
        let (_, gx, gz) = world.terrain.sample(glade.x, glade.z);
        let downhill = (-gz).atan2(-gx);
        let stand = |world: &Self, angle: f32, distance: f32| {
            let (x, z) = (glade.x + angle.cos() * distance, glade.z + angle.sin() * distance);
            Vec3::new(x, world.terrain.height(x, z), z)
        };
        let mut rng = Rng::new(seed ^ 0x1A4D);
        let hero = stand(&world, downhill + 0.35, 9.0);
        world.instances.push(Instance::new(hero - Vec3::new(0.0, 0.2, 0.0), 1.0, 1.1, palette.ancient[0], 5));
        if let Some(&root) = landmark.get("ruin") {
            let at = stand(&world, downhill - 0.75, 17.0);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.5, 0.0), 0.9 - downhill, 1.0, root, 1));
        }
        if let Some(&root) = landmark.get("teapot") {
            let at = stand(&world, downhill - 0.1, 15.0);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.12, 0.0), 0.6, 1.0, root, 2));
            // The pot stands in a formal garden: a lawn inside a ring of
            // borders, with gaps to walk through.
            world.terrain.turf(at.x, at.z, 7.5, 100);
            for index in 0..6 {
                let angle = downhill + 0.52 + index as f32 * std::f32::consts::FRAC_PI_3;
                let (x, z) = (at.x + angle.cos() * props::BORDER_RADIUS, at.z + angle.sin() * props::BORDER_RADIUS);
                let place = Vec3::new(x, world.terrain.surface(x, z).0, z);
                let yaw = std::f32::consts::FRAC_PI_2 - angle;
                let bed = Instance::new(place, yaw, 1.0, borders[index % borders.len()], 900 + index as u32);
                world.instances.push(bed.tilted(world.terrain.normal(x, z)));
            }
        }
        if let Some(&root) = landmark.get("pavilion") {
            let direction = downhill + 1.75;
            let mut at = stand(&world, direction, 8.5);
            // The floor clears the highest ground beneath it, and the grass.
            for index in 0..49 {
                let (x, z) = ((index % 7) as f32 * 0.6 - 1.8, (index / 7) as f32 * 0.6 - 1.8);
                at.y = at.y.max(world.terrain.surface(at.x + x, at.z + z).0);
            }
            at.y += 0.08;
            world.terrain.mow(at.x, at.z, 2.9);
            let yaw = downhill + std::f32::consts::FRAC_PI_2;
            world.pavilion = Some(world.instances.len() as u32);
            let instance = Instance::new(at, -yaw, 1.0, root, 6);
            world.instances.push(instance);
            if let (Some(&pot_root), Some(&(spout, handle, width))) = (landmark.get("teapot"), pot.get()) {
                world.tea = Some(Tea {
                    seat: at + super::scatter::rotate(instance.rotation, -hero::TABLE),
                    yaw,
                    pot: pot_root,
                    spout,
                    handle,
                    scale: 0.24 / width,
                });
            }
        }
        // Round beds and clipped columns lead up to the pavilion, and maples
        // stand behind it.
        if let Some(&root) = landmark.get("round bed") {
            for (index, (direction, distance)) in [(1.2, 6.8), (2.25, 6.2), (1.45, 13.2), (2.05, 13.0)].into_iter().enumerate() {
                let at = stand(&world, downhill + direction, distance);
                world.terrain.turf(at.x, at.z, 3.0, 100);
                let bed = Instance::new(at, index as f32, 1.0, root, 910 + index as u32);
                world.instances.push(bed.tilted(world.terrain.normal(at.x, at.z)));
            }
        }
        for (root, direction, distance, scale) in [
            (palette.maple[0], 1.75, 14.0, 1.0), (palette.maple[1], 1.35, 17.5, 0.85), (palette.cypress[0], 0.75, 20.0, 0.8),
            (palette.cypress[0], 1.0, 21.0, 0.95), (palette.cypress[0], -0.42, 23.5, 0.85), (palette.cypress[0], 0.2, 23.5, 0.8),
        ] {
            let at = stand(&world, downhill + direction, distance);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.1, 0.0), direction * 5.0, scale, root, 920));
        }
        // Something to practise on, a few steps from where the story starts.
        for (root, direction, distance, scale) in [
            (palette.birch[0], 2.45, 12.5, 0.8), (palette.rock[1], -2.5, 9.0, 1.15), (palette.rock[2], -2.2, 12.5, 0.9),
        ] {
            let at = stand(&world, downhill + direction, distance);
            world.instances.push(Instance::new(at - Vec3::new(0.0, 0.15, 0.0), direction, scale, root, 77));
            world.dummies.push(at);
        }
        if let Some(&root) = landmark.get("lantern") {
            for index in 0..9 {
                let at = stand(&world, downhill + index as f32 * 0.7 + rng.signed() * 0.2, 7.0 + 9.0 * rng.unit());
                world.instances.push(Instance::new(at, rng.index(6) as f32 * std::f32::consts::FRAC_PI_3, 1.0, root, index));
                world.lanterns.push((at + Vec3::new(0.0, 0.9, 0.0), world.instances.len() as u32 - 1));
            }
        }
        let eye = stand(&world, downhill + 3.0, 14.0) + Vec3::new(0.0, 2.2, 0.0);
        let target = stand(&world, downhill, 26.0) + Vec3::new(0.0, 4.2, 0.0);
        world.camera = Camera::looking_at(eye, target, 62.0);
        world.start = (stand(&world, downhill + 2.9, 7.0), world.camera.yaw);
        // Last, so it can keep clear of everything already standing.
        super::doodads::furnish(&mut world, seed, downhill);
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
        world.colliders.set_shape(root, Shape::tree(&skeleton));
        world.start = (Vec3::new(1.5, 6.0, height * 0.6), 0.0);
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
            let skeleton = Skeleton::grow(species, seed);
            (SurfelAsset::build(species.name(), skeleton.skin()), Shape::tree(&skeleton))
        });
        let spacing = 9.0;
        let side = (count as f32).sqrt().ceil() as usize;
        // The root grid must cover the orchard with power-of-two tiles.
        let size = ((side as f32 * spacing * 1.1) as u32).next_power_of_two().clamp(1024, 32_768) as f32;
        let camera = Camera::looking_at(Vec3::new(0.0, 32.0, 0.0), Vec3::new(60.0, 14.0, -90.0), 62.0);
        let mut world = Self::new("stress", Terrain::flat(1024, size, 6.0), camera);
        let roots: Vec<u32> = assets
            .into_iter()
            .map(|(asset, shape)| {
                let root = world.add_asset(&asset);
                world.colliders.set_shape(root, shape);
                root
            })
            .collect();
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

/// Tip of the spout, middle of the handle, and the width between them. The
/// spout is whatever reaches farthest from the knob on the lid.
fn measure_pot(surfels: &[SourceSurfel]) -> (Vec3, Vec3, f32) {
    let highest = surfels.iter().map(|surfel| surfel.position.y).fold(0.0, f32::max);
    let knob: Vec<Vec3> = surfels.iter().map(|surfel| surfel.position).filter(|p| p.y > highest * 0.97).collect();
    let axis = knob.iter().fold(Vec3::ZERO, |sum, p| sum + *p) / knob.len() as f32;
    let flat = |p: Vec3| Vec3::new(p.x - axis.x, 0.0, p.z - axis.z);
    let farthest = |score: &dyn Fn(Vec3) -> f32| {
        surfels.iter().map(|surfel| surfel.position).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(axis)
    };
    let tip = farthest(&|p| flat(p).length());
    let toward = flat(tip).normalized_or(Vec3::new(1.0, 0.0, 0.0));
    let far = farthest(&|p| -flat(p).dot(toward));
    // The middle of the grip, where the handle runs clear of the body.
    let grip: Vec<Vec3> = surfels.iter().map(|surfel| surfel.position).filter(|p| flat(*p).dot(toward) < flat(far).dot(toward) * 0.9).collect();
    let handle = grip.iter().fold(Vec3::ZERO, |sum, p| sum + *p) / grip.len().max(1) as f32;
    (tip, handle, flat(tip).dot(toward) - flat(far).dot(toward))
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
