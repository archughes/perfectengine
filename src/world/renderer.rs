//! GPU-driven surfel world renderer.
//!
//! Frame outline, all of it compute:
//!
//! 1. Three sun-shadow cascades and one for the clouds: LOD traversal, then
//!    depth splats.
//! 2. Main view phase 1: traverse, testing clusters against last frame's
//!    hierarchical depth; splat survivors; rebuild the depth hierarchy.
//! 3. Main view phase 2: re-test only what phase 1 rejected, now against this
//!    frame's depth; splat whatever was wrongly rejected.
//! 4. The sea, into a layer of its own, tested against the finished depth.
//! 5. Resolve surfel identities to a G-buffer, light it, resolve temporally,
//!    add bloom, tone-map, and pack the image for copy or readback.

use std::sync::{Arc, Mutex};

use wesl_core::include_wesl;

use crate::geometry::implicit::Vec3;
use super::asset::SurfelAsset;
use super::camera::Camera;
use super::clouds;
use super::gpu::{Gpu, Slot};
use super::heavens;
use super::holes::{self, Hole};
use super::overlay::Placement;
use super::scatter::Instance;
use super::scenes::{AssetSlot, World};
use super::sunder::Edit;
use super::tidepool;

const CASCADES: usize = 4;
const CASCADE_RADII: [f32; CASCADES] = [17.0, 75.0, 520.0, 4000.0];
/// The last cascade holds the clouds and nothing else.
const CLOUD_CASCADE: usize = 3;
const CLOUD_SHADOW_RESOLUTION: u32 = 640;
const HZB_LEVELS: usize = 12;
pub const MAX_LIGHTS: usize = 48;
/// Moving instances per frame, not counting clouds.
pub const MAX_PARTS: usize = 768;
/// Moving instances per frame; matches LIVE_CAPACITY in common.wesl.
pub const MAX_LIVE: usize = 1280;
const VIEW_ORTHO: u32 = 1;
const VIEW_GRASS: u32 = 2;
const VIEW_SWEEP: u32 = 4;
const VIEW_SEA: u32 = 8;
/// Root tiles of the sea and halvings below them; matches scene.wesl.
const SEA_ROOTS: u32 = 32 * 32;
const SEA_LEVELS: usize = 11;
const VIEW_CLOUDS: u32 = 16;
/// The widest cascade is redrawn this often; its casters are hundreds of
/// metres away and the sun moves slowly.
const FAR_CASCADE_INTERVAL: u32 = 8;
const QUEUE_CAPACITY: u64 = 1 << 20;
const QUEUE_BYTES: u64 = 16 + QUEUE_CAPACITY * 8;
/// Uniform slots are spaced by the largest alignment Vulkan may demand.
const UNIFORM_STRIDE: u64 = 256;
pub const OVERLAY_SIZE: [u32; 2] = [480, 340];
const BLOOM_LEVELS: usize = 5;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct ViewUniform {
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    position: [f32; 4],
    prev_right: [f32; 4],
    prev_up: [f32; 4],
    prev_forward: [f32; 4],
    prev_position: [f32; 4],
    size: [f32; 4],
    jitter: [f32; 4],
    lod: [f32; 4],
    cull: [f32; 4],
    flags: [u32; 4],
}

unsafe impl bytemuck::Zeroable for ViewUniform {}
unsafe impl bytemuck::Pod for ViewUniform {}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct GlobalUniform {
    light_direction: [f32; 4],
    light_color: [f32; 4],
    sun_direction: [f32; 4],
    wind: [f32; 4],
    terrain: [f32; 4],
    ground: [f32; 4],
    season: [f32; 4],
    counts: [u32; 4],
    hero: [f32; 4],
    wake: [f32; 4],
    drift: [f32; 4],
    shock: [f32; 4],
    moon: [f32; 4],
    stars: [f32; 4],
    bound_levels: [[u32; 4]; 3],
    hzb_levels: [[u32; 4]; HZB_LEVELS],
    lights: [[f32; 4]; MAX_LIGHTS],
    pools: [[f32; 4]; tidepool::MAX_POOLS],
    /// Hull position (w: present), its turn, the blade tips, drift and splash.
    boat: [[f32; 4]; 4],
    vapour: [f32; 4],
    hole_bound: [f32; 4],
    holes: [[[f32; 4]; 3]; holes::MAX_POINTS],
    /// Share of the snowflakes and the spray.
    detail: [f32; 4],
}

unsafe impl bytemuck::Zeroable for GlobalUniform {}
unsafe impl bytemuck::Pod for GlobalUniform {}

/// Sun, sky, weather and season. Everything is animatable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    /// Local solar time in hours; 6 is sunrise, 12 noon, 18 sunset.
    pub hour: f32,
    /// 0 midsummer, 1 autumn, 2 midwinter, 3 spring, wrapping at 4.
    pub season: f32,
    /// Whole days gone by: they move the moon through its phases.
    pub day: f32,
    pub wind: f32,
    pub wind_heading: f32,
    pub cloudiness: f32,
    pub fog: f32,
    pub time: f32,
    /// Height of the sea in metres; None follows the hour.
    pub tide: Option<f32>,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            hour: 16.4,
            season: 0.0,
            day: 0.0,
            wind: 0.45,
            wind_heading: 0.7,
            cloudiness: 0.55,
            fog: 0.0014,
            time: 0.0,
            tide: None,
        }
    }
}

/// What changes from frame to frame besides camera and weather.
#[derive(Clone, Debug, Default)]
pub struct Live {
    /// Up to [`MAX_LIGHTS`] entries from [`World::lights`].
    pub lights: Vec<[f32; 4]>,
    /// Up to [`MAX_PARTS`] moving instances: the character and severed pieces.
    pub parts: Vec<Instance>,
    /// Character position and speed: grass bends and leaves stir around it.
    pub hero: Option<[f32; 4]>,
    /// The trail torn through the clouds, oldest point first.
    pub holes: Vec<Hole>,
    /// A blast wave along the ground: where it started, and metres travelled.
    pub shock: Option<[f32; 4]>,
    /// The boat, from `Boat::uniform`; all zero without one.
    pub boat: [[f32; 4]; 4],
}

struct SeasonLook {
    autumn: f32,
    spring: f32,
    snow: f32,
    leaves: f32,
}

impl Environment {
    /// Still water level. Two tides a day: high at four, low at ten.
    pub fn sea_level(&self) -> f32 {
        self.tide.unwrap_or_else(|| 0.45 * ((self.hour - 4.0) / 12.0 * std::f32::consts::TAU).cos())
    }

    pub fn sun_direction(&self) -> Vec3 {
        let angle = (self.hour - 6.0) / 12.0 * std::f32::consts::PI;
        // A mid-latitude arc: the sun never passes straight overhead.
        Vec3::new(angle.cos(), angle.sin() * 0.82, angle.sin() * 0.57 + 0.12).normalized_or(Vec3::new(0.0, 1.0, 0.0))
    }

    fn season_look(&self) -> SeasonLook {
        let s = self.season.rem_euclid(4.0);
        let ramp = |low: f32, high: f32| super::noise::smoothstep(low, high, s);
        SeasonLook {
            autumn: ramp(0.35, 1.15) * (1.0 - ramp(2.4, 2.6)),
            spring: ramp(2.55, 2.9) * (1.0 - ramp(3.5, 4.0)),
            snow: ramp(1.55, 2.0) * (1.0 - ramp(2.3, 2.7)),
            leaves: 1.0 - 0.995 * ramp(1.05, 1.75) * (1.0 - ramp(2.55, 3.1)),
        }
    }
}

/// Knobs that trade image quality for speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// Share of the window's width and height that is really drawn; the rest
    /// is enlarged.
    pub scale: f32,
    /// Clusters refine until their surfels project below this many pixels.
    pub lod_pixels: f32,
    pub shadow_resolution: u32,
    pub shadow_lod_pixels: f32,
    pub occlusion_culling: bool,
    pub shadows: bool,
    pub grass: bool,
    pub temporal: bool,
    /// Share of the distance that grass is drawn to.
    pub grass_distance: f32,
    /// Frames from one drawing of the near shadows to the next. Those further
    /// away wait longer in proportion.
    pub shadow_every: u32,
    /// Lanterns and fireflies that give light, nearest first.
    pub lamps: u32,
    /// Shadows in the haze.
    pub shafts: bool,
    /// The scene in water and polished things; without it, only the sky.
    pub reflections: bool,
    /// Share of the snowflakes and of the spray.
    pub flakes: f32,
}

impl Quality {
    /// Rows of a shadow map can only be copied in steps of 64 texels.
    fn rounded(self) -> Self {
        Self { shadow_resolution: self.shadow_resolution.next_multiple_of(64), ..self }
    }

    /// For older GPUs that may take their time.
    pub fn low() -> Self {
        Self { lod_pixels: 1.7, shadow_resolution: 1024, shadow_lod_pixels: 5.0, ..Self::default() }
    }

    pub fn medium() -> Self {
        Self { lod_pixels: 1.3, shadow_resolution: 1280, shadow_lod_pixels: 4.5, ..Self::default() }
    }

    /// For older GPUs in motion: 60 frames per second on a GTX 650 at 960x540.
    pub fn minimum() -> Self {
        Self {
            scale: 0.36, lod_pixels: 2.0, shadow_resolution: 384, shadow_lod_pixels: 8.0, shadow_every: 4,
            grass_distance: 0.6, lamps: 8, shafts: false, flakes: 0.5, ..Self::default()
        }
    }
}

impl Default for Quality {
    fn default() -> Self {
        Self {
            scale: 1.0,
            lod_pixels: 1.0,
            shadow_resolution: 1536,
            shadow_lod_pixels: 4.0,
            occlusion_culling: true,
            shadows: true,
            grass: true,
            temporal: true,
            grass_distance: 1.0,
            shadow_every: 1,
            lamps: MAX_LIGHTS as u32,
            shafts: true,
            reflections: true,
            flakes: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugView {
    #[default]
    None,
    Clusters,
    Surfels,
    Normals,
    Albedo,
    Occlusion,
}

impl DebugView {
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::Clusters,
            Self::Clusters => Self::Surfels,
            Self::Surfels => Self::Normals,
            Self::Normals => Self::Albedo,
            Self::Albedo => Self::Occlusion,
            Self::Occlusion => Self::None,
        }
    }
}

pub const STAGES: [&str; 8] = [
    "sky", "shadows", "cull+splat", "depth pyramid", "disocclusion", "resolve", "lighting", "post",
];

/// Counters from a recently completed frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    pub clusters: [u32; 2],
    pub deferred: u32,
    pub shadow_clusters: [u32; CASCADES],
    /// Milliseconds per entry of [`STAGES`]; None without timestamp queries.
    pub stage_ms: Option<[f32; STAGES.len()]>,
}

impl FrameStats {
    /// Upper bound: clusters are up to 64 surfels, most of them exactly 64.
    pub fn splats(&self) -> u64 {
        (self.clusters[0] as u64 + self.clusters[1] as u64) * 64
    }

    pub fn overflowed(&self) -> bool {
        let limit = QUEUE_CAPACITY as u32;
        self.clusters.iter().chain(&self.shadow_clusters).chain([&self.deferred]).any(|&count| count > limit)
    }
}

struct Queues {
    ping: wgpu::Buffer,
    pong: wgpu::Buffer,
    visible: [wgpu::Buffer; 2],
    visible_shadow: wgpu::Buffer,
    deferred: wgpu::Buffer,
    scratch: wgpu::Buffer,
    /// Pristine headers: 16 bytes for traversal queues, 16 for visible lists.
    templates: wgpu::Buffer,
}

struct SceneBuffers {
    nodes: wgpu::Buffer,
    /// The second bank takes what one binding cannot hold.
    surfels: [wgpu::Buffer; 2],
    /// Surfels in the first bank.
    bank: usize,
    /// Scenery, then MAX_LIVE movers, clouds last, then the same movers one frame ago.
    instances: wgpu::Buffer,
    /// What has been dug; see sand.rs.
    sand: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    scenery: u32,
    clouds: clouds::Shapes,
    heavens: heavens::Bodies,
    root_tiles: u32,
    terrain: [f32; 4],
    smallest_cell: f32,
    bound_levels: [[u32; 4]; 3],
    grass_distance: f32,
    pools: [[f32; 4]; tidepool::MAX_POOLS],
    traversal_levels: usize,
}

struct Layouts {
    scene: wgpu::BindGroupLayout,
    traverse: wgpu::BindGroupLayout,
    splat: wgpu::BindGroupLayout,
    surfels: wgpu::BindGroupLayout,
    hzb: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    resolve_sea: wgpu::BindGroupLayout,
    sky_lut: wgpu::BindGroupLayout,
    sky_ambient: wgpu::BindGroupLayout,
    shade: wgpu::BindGroupLayout,
    temporal: wgpu::BindGroupLayout,
    bloom_down: wgpu::BindGroupLayout,
    bloom_up: wgpu::BindGroupLayout,
    present: wgpu::BindGroupLayout,
}

struct Kernels {
    seed: wgpu::ComputePipeline,
    expand: wgpu::ComputePipeline,
    /// Depth and identity at once, given 64-bit atomics.
    splat: Option<wgpu::ComputePipeline>,
    /// For assets, for land and sea, and for what is in the air.
    gather: [wgpu::ComputePipeline; 3],
    recheck: [wgpu::ComputePipeline; 3],
    tally: wgpu::ComputePipeline,
    draw_shadow: wgpu::ComputePipeline,
    draw_depth: wgpu::ComputePipeline,
    draw_identity: wgpu::ComputePipeline,
    spilled_identity: wgpu::ComputePipeline,
    hzb: wgpu::ComputePipeline,
    shadow_tiles: wgpu::ComputePipeline,
    resolve: [wgpu::ComputePipeline; 2],
    resolve_sea: wgpu::ComputePipeline,
    sky_lut: wgpu::ComputePipeline,
    sky_ambient: wgpu::ComputePipeline,
    shade: [wgpu::ComputePipeline; 3],
    /// What `shade` is made from again when shafts or reflections change.
    shade_module: wgpu::ShaderModule,
    temporal: wgpu::ComputePipeline,
    bloom_down: wgpu::ComputePipeline,
    bloom_up: wgpu::ComputePipeline,
    present: wgpu::ComputePipeline,
}

/// The same clusters and target, for either way of drawing surfels.
struct SplatGroups {
    clusters: wgpu::Buffer,
    direct: wgpu::BindGroup,
    stored: wgpu::BindGroup,
}

/// Resources that depend on the output resolution or shadow resolution.
struct Targets {
    width: u32,
    height: u32,
    /// Size of the finished picture, which may be enlarged.
    full: [u32; 2],
    /// Row length of the packed image in pixels, padded for texture copies.
    stride: u32,
    pixels: wgpu::Buffer,
    /// Depth and identity of the sea's surfels.
    water: wgpu::Buffer,
    shadows: wgpu::Buffer,
    /// The same, two by two, where lighting reads it.
    shadow_atlas: wgpu::Texture,
    packed: wgpu::Buffer,
    hzb_levels: [[u32; 4]; HZB_LEVELS],
    hzb_count: usize,
    traverse_groups: TraverseGroups,
    splat_main: [SplatGroups; 2],
    splat_shadow: SplatGroups,
    splat_sea: SplatGroups,
    /// Counts and dispatch sizes of the surfels set up for drawing.
    lists: wgpu::Buffer,
    list_sizes: wgpu::Buffer,
    hzb_group: wgpu::BindGroup,
    tiles_group: wgpu::BindGroup,
    resolve_group: wgpu::BindGroup,
    resolve_sea_group: wgpu::BindGroup,
    /// Indexed by which history texture receives this frame.
    shade_groups: [wgpu::BindGroup; 2],
    temporal_groups: [wgpu::BindGroup; 2],
    present_groups: [wgpu::BindGroup; 2],
    bloom_down_groups: [Vec<wgpu::BindGroup>; 2],
    bloom_up_groups: Vec<wgpu::BindGroup>,
    bloom_sizes: Vec<[u32; 2]>,
}

/// Bind groups for one traversal: seed/pong-to-ping and ping-to-pong.
struct TraversePair {
    to_ping: wgpu::BindGroup,
    to_pong: wgpu::BindGroup,
}

struct TraverseGroups {
    shadow: TraversePair,
    first: TraversePair,
    second: TraversePair,
    /// Consumes the deferred queue at the start of phase 2.
    retry: wgpu::BindGroup,
}

const QUERY_COUNT: u32 = STAGES.len() as u32 + 1;
const STATS_WORDS: u64 = 4 * (3 + CASCADES as u64);

struct StatsReadback {
    staging: wgpu::Buffer,
    queries: Option<(wgpu::QuerySet, wgpu::Buffer)>,
    period: f32,
    state: Arc<Mutex<ReadbackState>>,
    latest: FrameStats,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadbackState {
    Idle,
    Pending,
    Ready,
}

pub struct WorldRenderer {
    pub gpu: Gpu,
    pub quality: Quality,
    pub debug: DebugView,
    /// Hands each stage to the GPU on its own. The picture is the same, but a
    /// slow GPU is never busy for so long that the system resets it.
    pub split: bool,
    /// Sorts what is visible before it is drawn. Where two surfels are equally
    /// near, the later one in the queue wins, and GPUs fill queues in any
    /// order; so only sorted frames can be compared pixel by pixel. Slow.
    pub stable: bool,
    /// Also waits for each stage and times it.
    pub careful: bool,
    /// The stages of the last careful frame and what each took, in seconds.
    pub timings: Vec<(&'static str, f32)>,
    layouts: Layouts,
    kernels: Kernels,
    queues: Queues,
    scene: SceneBuffers,
    targets: Targets,
    globals: wgpu::Buffer,
    views: wgpu::Buffer,
    cascades: wgpu::Buffer,
    stages: wgpu::Buffer,
    ambient: wgpu::Buffer,
    sky_lut_group: wgpu::BindGroup,
    sky_ambient_group: wgpu::BindGroup,
    sky: wgpu::TextureView,
    overlay: wgpu::TextureView,
    placement: Placement,
    linear_clamp: wgpu::Sampler,
    previous: Option<ViewUniform>,
    parts: Vec<Instance>,
    clouds: Vec<Instance>,
    wake: [f32; 4],
    /// Snow cells seeded this frame.
    snow_cells: u32,
    /// Points of the trail through the clouds.
    hole_points: u32,
    time: f32,
    cascade_views: [ViewUniform; CASCADES],
    cascade_dirty: [bool; CASCADES],
    cascade_stale: bool,
    frame: u32,
    stats: StatsReadback,
}

/// Slots inside the `stages` uniform buffer. They never change after creation
/// except for the last two, which depend on the output size and history.
const STAGE_OCCLUSION: u64 = 0; // 0, 1, 2
const STAGE_SPLAT: u64 = 3; // 0..4, then one per cascade
const STAGE_CASCADE: u64 = STAGE_SPLAT + 4;
const STAGE_HZB: u64 = STAGE_CASCADE + CASCADES as u64; // 0..HZB_LEVELS
const STAGE_TILES: u64 = STAGE_HZB + HZB_LEVELS as u64; // two per cascade
const STAGE_TEMPORAL: u64 = STAGE_TILES + 2 * CASCADES as u64;
const STAGE_PRESENT: u64 = STAGE_TEMPORAL + 1;
const STAGE_COUNT: u64 = STAGE_PRESENT + 1;

/// The splatter's `Lists`, and where its dispatch sizes are.
const LIST_BYTES: u64 = 96;
const LIST_FRESH: u64 = 32;
const LIST_ALL: u64 = 48;
const LIST_LATER: u64 = 64;
const LIST_AGAIN: u64 = 80;

/// Where the sea's view lies among the uniforms: after the cascades.
const SEA_VIEW: u32 = UNIFORM_STRIDE as u32 * (1 + CASCADES as u32);

/// 40 x 40 cells; matches SPRAY_SIDE in scene.wesl.
const SPRAY_CELLS: u32 = 1600;

/// 12 x 6 x 12 cells; matches SNOW_GRID in scene.wesl.
const SNOW_CELLS: u32 = 864;

const SKY_SIZE: [u32; 2] = [192, 128];
const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

impl WorldRenderer {
    pub fn new(gpu: Gpu, world: &World, width: u32, height: u32, quality: Quality) -> Result<Self, String> {
        let quality = quality.rounded();
        let layouts = create_layouts(&gpu);
        let kernels = create_kernels(&gpu, &layouts, &quality);
        let copyable = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let globals = gpu.buffer("World Globals", size_of::<GlobalUniform>() as u64, copyable);
        let views = gpu.buffer("World Views", UNIFORM_STRIDE * (2 + CASCADES as u64), copyable);
        let cascades = gpu.buffer("Shadow Cascades", (size_of::<ViewUniform>() * CASCADES) as u64, copyable);
        let stages = gpu.buffer("Stage Parameters", UNIFORM_STRIDE * STAGE_COUNT, copyable);
        let ambient = gpu.buffer("Ambient Cube", 8 * 16, wgpu::BufferUsages::STORAGE);
        for value in 0..3u32 {
            gpu.queue.write_buffer(&stages, (STAGE_OCCLUSION + value as u64) * UNIFORM_STRIDE, bytemuck::bytes_of(&[value, 0, 0, 0]));
        }
        // Phase, and what is known of the depth: nothing, last frame's, this one's.
        for (index, pass) in [[0u32, 0], [0, 2], [1, 1], [0, 1]].iter().enumerate() {
            let pass = [pass[0], pass[1], 0, 0, 0, 0, 0, 0];
            gpu.queue.write_buffer(&stages, (STAGE_SPLAT + index as u64) * UNIFORM_STRIDE, bytemuck::bytes_of(&pass));
        }

        let linear_clamp = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let sky = gpu.texture(
            "Sky Radiance", [SKY_SIZE[0], SKY_SIZE[1], 1], HDR,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING, None,
        );
        let overlay = gpu.texture(
            "HUD Overlay", [OVERLAY_SIZE[0], OVERLAY_SIZE[1], 1], wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            Some(&vec![0; (OVERLAY_SIZE[0] * OVERLAY_SIZE[1] * 4) as usize]),
        );
        let sky_lut_group = gpu.bind("Sky LUT", &layouts.sky_lut, &[
            (0, globals.as_entire_binding()),
            (2, wgpu::BindingResource::TextureView(&sky)),
        ]);
        let sky_ambient_group = gpu.bind("Sky Ambient", &layouts.sky_ambient, &[
            (0, globals.as_entire_binding()),
            (1, ambient.as_entire_binding()),
            (3, wgpu::BindingResource::TextureView(&sky)),
            (4, wgpu::BindingResource::Sampler(&linear_clamp)),
        ]);

        let queues = create_queues(&gpu);
        let scene = upload_scene(&gpu, &layouts, world, &globals, &views, &linear_clamp)?;
        let stats = StatsReadback {
            staging: gpu.buffer(
                "Frame Statistics", STATS_WORDS * 4 + QUERY_COUNT as u64 * 8,
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            ),
            queries: gpu.timestamps.then(|| (
                gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("World Stage Timestamps"),
                    count: QUERY_COUNT,
                    ty: wgpu::QueryType::Timestamp,
                }),
                gpu.buffer(
                    "Timestamp Resolve", QUERY_COUNT as u64 * 8,
                    wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                ),
            )),
            period: gpu.queue.get_timestamp_period(),
            state: Arc::new(Mutex::new(ReadbackState::Idle)),
            latest: FrameStats::default(),
        };
        let shared = SharedBindings {
            globals: &globals, views: &views, cascades: &cascades, stages: &stages, ambient: &ambient,
            sky: &sky, overlay: &overlay, linear_clamp: &linear_clamp,
        };
        let targets = create_targets(&gpu, &layouts, &queues, &shared, width, height, &quality)?;
        Ok(Self {
            gpu, quality, debug: DebugView::None, split: true, stable: false, careful: false, timings: Vec::new(), layouts, kernels, queues, scene, targets,
            globals, views, cascades, stages, ambient, sky_lut_group, sky_ambient_group,
            sky, overlay, placement: Placement::default(), linear_clamp,
            previous: None,
            parts: Vec::new(),
            clouds: Vec::new(),
            wake: [0.0; 4],
            snow_cells: 0,
            hole_points: 0,
            time: 0.0,
            cascade_views: [ViewUniform::default(); CASCADES],
            cascade_dirty: [true; CASCADES],
            cascade_stale: false,
            frame: 0,
            stats,
        })
    }

    /// Of the finished picture.
    pub fn size(&self) -> (u32, u32) {
        self.targets.full.into()
    }

    /// Of what is drawn before it is enlarged.
    pub fn drawn_size(&self) -> (u32, u32) {
        (self.targets.width, self.targets.height)
    }

    pub fn stats(&self) -> FrameStats {
        self.stats.latest
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        if (width, height) == self.size() {
            return Ok(());
        }
        self.rebuild_targets(width, height)
    }

    pub fn set_quality(&mut self, quality: Quality) -> Result<(), String> {
        let quality = quality.rounded();
        let rebuild = quality.shadow_resolution != self.quality.shadow_resolution || quality.scale != self.quality.scale;
        if quality.shadows != self.quality.shadows {
            self.cut();
        }
        let relight = (quality.shafts, quality.reflections) != (self.quality.shafts, self.quality.reflections);
        self.quality = quality;
        if relight {
            self.kernels.shade = shade_kernels(&self.gpu, &self.layouts, &self.kernels.shade_module, &self.quality);
        }
        if rebuild {
            let (width, height) = self.size();
            self.rebuild_targets(width, height)?;
        }
        Ok(())
    }

    fn rebuild_targets(&mut self, width: u32, height: u32) -> Result<(), String> {
        let shared = SharedBindings {
            globals: &self.globals, views: &self.views, cascades: &self.cascades, stages: &self.stages,
            ambient: &self.ambient, sky: &self.sky, overlay: &self.overlay, linear_clamp: &self.linear_clamp,
        };
        self.targets = create_targets(
            &self.gpu, &self.layouts, &self.queues, &shared, width, height, &self.quality,
        )?;
        self.previous = None;
        Ok(())
    }

    /// Forgets temporal history, e.g. after a camera cut.
    pub fn cut(&mut self) {
        self.previous = None;
    }

    pub fn load_world(&mut self, world: &World) -> Result<(), String> {
        self.scene = upload_scene(&self.gpu, &self.layouts, world, &self.globals, &self.views, &self.linear_clamp)?;
        self.cut();
        Ok(())
    }

    /// Rewrites one asset in place. Returns false if it does not fit its slot.
    pub fn update_asset(&self, slot: &AssetSlot, asset: &SurfelAsset) -> bool {
        let Some((nodes, surfels)) = World::rebase_into(slot, asset) else {
            return false;
        };
        self.gpu.queue.write_buffer(&self.scene.nodes, slot.root as u64 * 48, bytemuck::cast_slice(&nodes));
        // A slot may straddle the two banks.
        let start = slot.surfel_offset as usize;
        let first = self.scene.bank.saturating_sub(start).min(surfels.len());
        let (low, high) = surfels.split_at(first);
        for (buffer, offset, part) in [
            (&self.scene.surfels[0], start, low),
            (&self.scene.surfels[1], (start + first).saturating_sub(self.scene.bank), high),
        ] {
            if !part.is_empty() {
                self.gpu.queue.write_buffer(buffer, offset as u64 * 16, bytemuck::cast_slice(part));
            }
        }
        true
    }

    /// A scale of 0 shows none.
    pub fn set_overlay(&mut self, rgba: &[u8], placement: Placement) {
        self.placement = placement;
        if placement.scale == 0 {
            return;
        }
        self.gpu.queue.write_texture(
            self.overlay.texture().as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(OVERLAY_SIZE[0] * 4),
                rows_per_image: Some(OVERLAY_SIZE[1]),
            },
            wgpu::Extent3d { width: OVERLAY_SIZE[0], height: OVERLAY_SIZE[1], depth_or_array_layers: 1 },
        );
    }

    /// Changes the uploaded scene in place, e.g. after something was cut.
    pub fn apply(&mut self, edits: &[Edit]) {
        for edit in edits {
            match edit {
                Edit::Instance(id, instance) => {
                    self.gpu.queue.write_buffer(&self.scene.instances, *id as u64 * 48, bytemuck::bytes_of(instance));
                }
                Edit::Node(index, node) => {
                    self.gpu.queue.write_buffer(&self.scene.nodes, *index as u64 * 48, bytemuck::bytes_of(node));
                }
                Edit::Asset(slot, asset) => {
                    let fits = self.update_asset(slot, asset);
                    debug_assert!(fits, "{} outgrew its slot", slot.name);
                }
                Edit::Sand(word, words) => {
                    self.gpu.queue.write_buffer(&self.scene.sand, *word as u64 * 4, bytemuck::cast_slice(words));
                }
            }
        }
        // Distant shadows are otherwise refreshed only now and then.
        self.cascade_stale |= edits.iter().any(|edit| matches!(edit, Edit::Node(..)));
    }

    /// Uploads whatever moves, and last frame's copy of it for motion vectors.
    fn write_parts(&mut self, parts: &[Instance], bodies: &[Instance], clouds: Vec<Instance>) {
        let current = &[&parts[..parts.len().min(MAX_PARTS)], bodies].concat()[..];
        // Slots can change hands when pieces come and go.
        let mut before: Vec<Instance> = current
            .iter()
            .enumerate()
            .map(|(index, now)| {
                let old = self.parts.get(index).filter(|old| self.previous.is_some() && (old.root, old.cuts) == (now.root, now.cuts));
                *old.unwrap_or(now)
            })
            .collect();
        // Clouds are known by their seeds.
        before.extend(clouds.iter().map(|now| {
            let old = self.clouds.binary_search_by_key(&now.seed, |old| old.seed).ok().filter(|_| self.previous.is_some());
            old.map_or(*now, |index| self.clouds[index])
        }));
        let first = self.scene.scenery as u64;
        let all = [current, &clouds].concat();
        for (offset, records) in [(0, &all), (MAX_LIVE as u64, &before)] {
            self.gpu.queue.write_buffer(&self.scene.instances, (first + offset) * 48, bytemuck::cast_slice(records));
        }
        self.parts = current.to_vec();
        self.clouds = clouds;
    }

    fn write_uniforms(&mut self, camera: &Camera, environment: &Environment, live: &Live, bgra: bool) {
        let bodies = heavens::bodies(&self.scene.heavens, environment, camera.position);
        let mut sky = clouds::drifting(&self.scene.clouds, environment, camera.position);
        let vapour = holes::vapour(&self.scene.clouds, &sky, camera.position);
        let trail = &live.holes[..live.holes.len().min(holes::MAX_POINTS)];
        holes::fill(&self.scene.clouds, &mut sky, camera.position, trail);
        self.write_parts(&live.parts, &bodies, sky);
        let (width, height) = (self.targets.width as f32, self.targets.height as f32);
        let (right, up, forward) = camera.basis();
        let focal = height * 0.5 / (camera.fov * 0.5).tan();
        let jitter = if self.quality.temporal && self.debug == DebugView::None {
            [halton(self.frame % 16 + 1, 2) - 0.5, halton(self.frame % 16 + 1, 3) - 0.5]
        } else {
            [0.0; 2]
        };
        let half_x = (width * 0.5 / focal).atan();
        let half_y = camera.fov * 0.5;
        let mut view = ViewUniform {
            right: xyzw(right, 0.0),
            up: xyzw(up, 0.0),
            forward: xyzw(forward, 0.0),
            position: xyzw(camera.position, 0.0),
            size: [width, height, focal, focal],
            jitter: [jitter[0], jitter[1], 0.0, 0.0],
            lod: [self.quality.lod_pixels, self.scene.smallest_cell, 0.0, 0.0],
            cull: [half_x.cos(), half_x.sin(), half_y.cos(), half_y.sin()],
            flags: [if self.quality.grass { VIEW_GRASS } else { 0 }, 0, 0, 0],
            ..ViewUniform::default()
        };
        let previous = self.previous.unwrap_or(view);
        view.prev_right = previous.right;
        view.prev_up = previous.up;
        view.prev_forward = previous.forward;
        view.prev_position = previous.position;
        view.size[3] = previous.size[2];
        view.jitter[2] = previous.jitter[0];
        view.jitter[3] = previous.jitter[1];

        let sun = environment.sun_direction();
        let night = heavens::night(environment);
        let (light, color) = heavens::key_light(environment);
        let moon = heavens::moon_direction(environment);
        let look = environment.season_look();
        // The disturbed air trails behind the character and calms down.
        let elapsed = (environment.time - self.time).clamp(0.0, 0.1);
        self.time = environment.time;
        // Far away when absent, so that nothing bends around it.
        let hero = live.hero.unwrap_or([0.0, 1.0e6, 0.0, 0.0]);
        let [x, y, z, speed] = hero;
        if self.previous.is_none() {
            self.wake = [x, y, z, 0.0];
        }
        let follow = 1.0 - (-7.0 * elapsed).exp();
        for (wake, hero) in self.wake.iter_mut().zip([x, y + 0.2, z]) {
            *wake += (hero - *wake) * follow;
        }
        self.wake[3] += (super::noise::smoothstep(1.5, 9.0, speed) - self.wake[3]) * (1.0 - (-3.0 * elapsed).exp());
        self.snow_cells = if look.snow > 0.55 { SNOW_CELLS } else { 0 };
        let (sin, cos) = environment.wind_heading.sin_cos();
        let drift = clouds::drift(0, environment) * elapsed;
        let global = GlobalUniform {
            light_direction: xyzw(light, 0.0),
            light_color: [color[0], color[1], color[2], 0.0],
            sun_direction: xyzw(sun, night),
            wind: [cos, sin, environment.wind, environment.time],
            terrain: self.scene.terrain,
            ground: [environment.sea_level(), self.scene.grass_distance * self.quality.grass_distance, look.snow, look.leaves],
            season: [look.autumn, look.spring, environment.cloudiness, environment.fog],
            counts: [self.instance_count(), self.scene.root_tiles, self.frame, self.debug as u32],
            hero,
            wake: self.wake,
            drift: [elapsed, self.snow_cells as f32, 0.0, 0.0],
            shock: live.shock.unwrap_or([0.0, 1.0e6, 0.0, 0.0]),
            moon: xyzw(moon, heavens::moonlight(environment)),
            stars: heavens::turn(environment),
            bound_levels: self.scene.bound_levels,
            hzb_levels: self.targets.hzb_levels,
            lights: std::array::from_fn(|index| match live.lights.get(index) {
                Some(light) if index < self.quality.lamps as usize => *light,
                _ => [0.0; 4],
            }),
            pools: self.scene.pools,
            boat: live.boat,
            vapour: [vapour, trail.len() as f32, drift.x, drift.z],
            hole_bound: holes::bound(trail),
            holes: std::array::from_fn(|index| trail.get(index).map_or([[0.0; 4]; 3], Hole::pack)),
            detail: [self.quality.flakes, 0.0, 0.0, 0.0],
        };
        self.hole_points = trail.len() as u32;
        for cascade in 0..CASCADES {
            // The nearest comes most often; the others take turns.
            let every = self.quality.shadow_every;
            let due = match cascade {
                0 => self.frame.is_multiple_of(every),
                1 => self.frame % (2 * every) == every / 2,
                CLOUD_CASCADE => self.frame % (FAR_CASCADE_INTERVAL * every) == 6 * every - 1,
                _ => self.frame % (FAR_CASCADE_INTERVAL * every) == 2 * every - 1,
            };
            self.cascade_dirty[cascade] = due || self.previous.is_none() || self.cascade_stale;
            if self.cascade_dirty[cascade] {
                let next = self.cascade_view(cascade, &view, forward, light);
                let old = std::mem::replace(&mut self.cascade_views[cascade], next);
                let new = &self.cascade_views[cascade];
                let moved = |axis: [f32; 4]| (0..3).map(|i| (new.position[i] - old.position[i]) * axis[i]).sum::<f32>();
                let (x, y) = ((moved(new.right) * new.size[2]).round() as i32, (-moved(new.up) * new.size[2]).round() as i32);
                let deeper = -moved(new.forward) / new.position[3];
                let known = if self.quality.occlusion_culling { 2 } else { 0 };
                self.gpu.queue.write_buffer(
                    &self.stages, (STAGE_CASCADE + cascade as u64) * UNIFORM_STRIDE,
                    bytemuck::bytes_of(&[0, known, x as u32, y as u32, deeper.to_bits(), shadow_tiles(cascade, self.quality.shadow_resolution)[1], 0, 0]),
                );
            }
        }

        self.cascade_stale = false;
        let queue = &self.gpu.queue;
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&global));
        queue.write_buffer(&self.views, 0, bytemuck::bytes_of(&view));
        let sea = ViewUniform { flags: [VIEW_SEA, 0, 0, 0], ..view };
        queue.write_buffer(&self.views, SEA_VIEW as u64, bytemuck::bytes_of(&sea));
        for (index, cascade) in self.cascade_views.iter().enumerate() {
            queue.write_buffer(&self.views, UNIFORM_STRIDE * (index as u64 + 1), bytemuck::bytes_of(cascade));
        }
        queue.write_buffer(&self.cascades, 0, bytemuck::cast_slice(&self.cascade_views));
        for level in 0..HZB_LEVELS as u32 {
            queue.write_buffer(
                &self.stages, (STAGE_HZB + level as u64) * UNIFORM_STRIDE,
                bytemuck::bytes_of(&[level, self.targets.width, self.targets.height, 0, 0, 0, 0, 0]),
            );
        }
        for cascade in 0..CASCADES {
            let (offset, resolution) = shadow_slice(cascade, self.quality.shadow_resolution);
            let [start, row] = shadow_tiles(cascade, self.quality.shadow_resolution);
            for level in 0..2 {
                queue.write_buffer(
                    &self.stages, (STAGE_TILES + (2 * cascade + level) as u64) * UNIFORM_STRIDE,
                    bytemuck::bytes_of(&[level as u32, resolution, offset, start, row, 0, 0, 0]),
                );
            }
        }
        let history_valid = self.previous.is_some() && self.quality.temporal && self.debug == DebugView::None;
        queue.write_buffer(&self.stages, STAGE_TEMPORAL * UNIFORM_STRIDE, bytemuck::bytes_of(&[history_valid as u32, 0, 0, 0]));
        let packed = |x: u32, y: u32| x | y << 16;
        let [left, top] = self.placement.origin;
        queue.write_buffer(&self.stages, STAGE_PRESENT * UNIFORM_STRIDE, bytemuck::bytes_of(&[
            self.targets.stride, bgra as u32 | self.placement.scale << 1, packed(self.targets.full[0], self.targets.full[1]), packed(left, top),
        ]));
        self.previous = Some(view);
    }

    /// Scenery and whatever moves this frame.
    fn instance_count(&self) -> u32 {
        self.scene.scenery + (self.parts.len() + self.clouds.len()) as u32
    }

    fn cascade_view(&self, index: usize, main: &ViewUniform, forward: Vec3, light: Vec3) -> ViewUniform {
        let eye = Vec3::new(main.position[0], main.position[1], main.position[2]);
        let radius = CASCADE_RADII[index];
        let (offset, resolution) = shadow_slice(index, self.quality.shadow_resolution);
        let resolution = resolution as f32;
        let scale = resolution / (radius * 2.0);
        let ahead = Vec3::new(forward.x, 0.0, forward.z).normalized_or(Vec3::ZERO);
        let axis = -light;
        let right = axis.cross(Vec3::new(0.0, 1.0, 0.0)).normalized_or(Vec3::new(1.0, 0.0, 0.0));
        let up = right.cross(axis);
        // Clouds are all around, and theirs must do for a turn of the head.
        let center = if index == CLOUD_CASCADE { eye } else { eye + ahead * (radius * 0.62) };
        // Snapping to whole texels keeps shadow edges still while walking.
        let snap = |v: f32| (v * scale).floor() / scale;
        let (x, y) = (snap(center.dot(right)), snap(center.dot(up)));
        // The near cascades only look far enough towards the sun to catch the
        // tallest trees; mountains beyond that are the widest cascade's job.
        let back = match index {
            0 | 1 => radius * 1.3 + 28.0 / light.y.max(0.14),
            2 => radius * 2.4,
            // Upstream to where the light comes in above the clouds.
            _ => radius + 1400.0 / light.y.max(0.14),
        };
        let range = back + radius * 1.6;
        let z = center.dot(axis) - back;
        ViewUniform {
            right: xyzw(right, 0.0),
            up: xyzw(up, 0.0),
            forward: xyzw(axis, 0.0),
            position: xyzw(right * x + up * y + axis * z, range),
            prev_right: main.right,
            prev_up: main.up,
            prev_forward: main.forward,
            prev_position: main.position,
            cull: main.cull,
            size: [resolution, resolution, scale, scale],
            lod: [self.quality.shadow_lod_pixels, self.scene.smallest_cell, back, 0.0],
            flags: [
                VIEW_ORTHO
                    | if index == 0 && self.quality.grass { VIEW_GRASS } else { 0 }
                    // Only a cascade drawn afresh for every view may leave out
                    // what this one can't see; the others outlive a turn.
                    | if index == 0 && self.quality.shadow_every == 1 { VIEW_SWEEP } else { 0 }
                    | if index == CLOUD_CASCADE { VIEW_CLOUDS } else { 0 },
                offset,
                self.scene.scenery + self.parts.len() as u32,
                0,
            ],
            ..ViewUniform::default()
        }
    }

    /// Renders one frame into the packed image buffer.
    pub fn render(
        &mut self,
        camera: &Camera,
        environment: &Environment,
        live: &Live,
        bgra: bool,
    ) -> wgpu::CommandEncoder {
        self.collect_stats();
        self.timings.clear();
        let had_history = self.previous.is_some();
        self.write_uniforms(camera, environment, live, bgra);
        let history = (self.frame & 1) as usize;
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Surfel World Frame"),
        });
        let sample = *self.stats.state.lock().unwrap() == ReadbackState::Idle;
        let mut timings = Vec::new();
        let mut stage = 0;
        let mut mark = |encoder: &mut wgpu::CommandEncoder| {
            if let (true, Some((queries, _))) = (sample, &self.stats.queries) {
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("Timestamp"),
                    timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                        query_set: queries,
                        beginning_of_pass_write_index: Some(stage),
                        end_of_pass_write_index: None,
                    }),
                });
                stage += 1;
            }
        };

        mark(&mut encoder);
        dispatch(&mut encoder, "Sky", &self.kernels.sky_lut, &[(&self.sky_lut_group, &[])],
            [SKY_SIZE[0].div_ceil(8), SKY_SIZE[1].div_ceil(8)]);
        dispatch(&mut encoder, "Ambient", &self.kernels.sky_ambient, &[(&self.sky_ambient_group, &[])], [1, 1]);
        encoder = self.hand_over(encoder, "sky and uploads", &mut timings);

        mark(&mut encoder);
        if !self.quality.shadows {
            // Empty maps stay empty until something makes new ones.
            if !had_history {
                encoder.clear_buffer(&self.targets.shadows, 0, None);
                (0..CASCADES).for_each(|cascade| self.copy_shadow(&mut encoder, cascade));
            }
        } else {
            for cascade in (0..CASCADES).filter(|&cascade| self.cascade_dirty[cascade]) {
                let (offset, resolution) = shadow_slice(cascade, self.quality.shadow_resolution);
                encoder.clear_buffer(&self.targets.shadows, offset as u64 * 4, Some((resolution as u64).pow(2) * 4));
                let view = UNIFORM_STRIDE as u32 * (cascade as u32 + 1);
                self.reset_visible(&mut encoder, &self.queues.visible_shadow);
                self.traverse(&mut encoder, view, 0, &self.targets.traverse_groups.shadow, None);
                encoder = self.hand_over(encoder, ["cull shadows 0", "cull shadows 1", "cull shadows 2", "cull shadows 3"][cascade], &mut timings);
                encoder = self.splat_stored(encoder, view, STAGE_CASCADE + cascade as u64, &self.targets.splat_shadow, Some(cascade), &mut timings);
                self.copy_shadow(&mut encoder, cascade);
                if sample {
                    encoder.copy_buffer_to_buffer(
                        &self.queues.visible_shadow, 0, &self.stats.staging, 16 * (3 + cascade as u64), 16,
                    );
                }
                encoder = self.hand_over(encoder, ["draw shadows 0", "draw shadows 1", "draw shadows 2", "draw shadows 3"][cascade], &mut timings);
            }
        }

        mark(&mut encoder);
        encoder.clear_buffer(&self.targets.pixels, 0, None);
        for queue in &self.queues.visible {
            self.reset_visible(&mut encoder, queue);
        }
        self.reset_queue(&mut encoder, &self.queues.deferred);
        let occlusion = self.quality.occlusion_culling && had_history;
        self.traverse(&mut encoder, 0, u64::from(occlusion), &self.targets.traverse_groups.first, None);
        encoder = self.sorted(encoder, &self.queues.visible[0]);
        encoder = self.hand_over(encoder, "cull", &mut timings);
        let known = if self.quality.occlusion_culling { 1 } else { 0 };
        encoder = self.splat(encoder, 0, known, &self.targets.splat_main[0], &mut timings);
        encoder = self.hand_over(encoder, "draw", &mut timings);

        mark(&mut encoder);
        if self.quality.occlusion_culling {
            self.build_hzb(&mut encoder);
        }
        mark(&mut encoder);
        if occlusion {
            self.traverse(&mut encoder, 0, 2, &self.targets.traverse_groups.second,
                Some((&self.targets.traverse_groups.retry, &self.queues.deferred)));
            encoder = self.sorted(encoder, &self.queues.visible[1]);
            encoder = self.splat(encoder, 0, 2, &self.targets.splat_main[1], &mut timings);
            self.build_hzb(&mut encoder);
            encoder = self.hand_over(encoder, "draw what was hidden", &mut timings);
        }
        encoder.clear_buffer(&self.targets.water, 0, None);
        if camera.position.y > environment.sea_level() {
            // The shadow pass is done with its queue by now.
            self.reset_visible(&mut encoder, &self.queues.visible_shadow);
            let test = if self.quality.occlusion_culling { 2 } else { 0 };
            self.traverse(&mut encoder, SEA_VIEW, test, &self.targets.traverse_groups.shadow, None);
            encoder = self.sorted(encoder, &self.queues.visible_shadow);
            // What the finished picture hides of the sea need not be drawn.
            let known = if self.quality.occlusion_culling { 3 } else { 0 };
            encoder = self.splat(encoder, SEA_VIEW, known, &self.targets.splat_sea, &mut timings);
            encoder = self.hand_over(encoder, "draw sea", &mut timings);
        }

        let tiles = [self.targets.width.div_ceil(8), self.targets.height.div_ceil(8)];
        // The debug views want to see which surfel is which.
        if self.debug == DebugView::None || self.debug == DebugView::Normals {
            dispatch(&mut encoder, "Resolve Sea", &self.kernels.resolve_sea,
                &[(&self.scene.bind_group, &[0]), (&self.targets.resolve_sea_group, &[])], tiles);
        }
        encoder = self.hand_over(encoder, "sea", &mut timings);
        mark(&mut encoder);
        for kernel in &self.kernels.resolve {
            dispatch(&mut encoder, "Resolve", kernel,
                &[(&self.scene.bind_group, &[0]), (&self.targets.resolve_group, &[])], tiles);
        }
        encoder = self.hand_over(encoder, "resolve", &mut timings);
        mark(&mut encoder);
        for (kernel, name) in self.kernels.shade.iter().zip(["light surfaces", "light water", "lighting"]) {
            dispatch(&mut encoder, "Lighting", kernel, &[(&self.targets.shade_groups[history], &[])], tiles);
            encoder = self.hand_over(encoder, name, &mut timings);
        }
        mark(&mut encoder);
        dispatch(&mut encoder, "Temporal", &self.kernels.temporal, &[(&self.targets.temporal_groups[history], &[])], tiles);
        let bloom_tiles = |level: usize| self.targets.bloom_sizes[level].map(|size| size.div_ceil(8));
        for (level, group) in self.targets.bloom_down_groups[history].iter().enumerate() {
            dispatch(&mut encoder, "Bloom Down", &self.kernels.bloom_down, &[(group, &[])], bloom_tiles(level));
        }
        for (step, group) in self.targets.bloom_up_groups.iter().enumerate() {
            dispatch(&mut encoder, "Bloom Up", &self.kernels.bloom_up, &[(group, &[])], bloom_tiles(BLOOM_LEVELS - 2 - step));
        }
        dispatch(&mut encoder, "Present", &self.kernels.present, &[(&self.targets.present_groups[history], &[])],
            self.targets.full.map(|size| size.div_ceil(8)));
        mark(&mut encoder);

        if sample {
            let staging = &self.stats.staging;
            encoder.copy_buffer_to_buffer(&self.queues.visible[0], 0, staging, 0, 16);
            encoder.copy_buffer_to_buffer(&self.queues.visible[1], 0, staging, 16, 16);
            encoder.copy_buffer_to_buffer(&self.queues.deferred, 0, staging, 32, 16);
            if let Some((queries, resolve)) = &self.stats.queries {
                encoder.resolve_query_set(queries, 0..QUERY_COUNT, resolve, 0);
                encoder.copy_buffer_to_buffer(resolve, 0, staging, STATS_WORDS * 4, QUERY_COUNT as u64 * 8);
            }
            *self.stats.state.lock().unwrap() = ReadbackState::Pending;
        }
        self.frame = self.frame.wrapping_add(1);
        encoder = self.hand_over(encoder, "finishing", &mut timings);
        self.timings = timings;
        encoder
    }

    /// Submits what is recorded so far, if stages go one by one, and goes on
    /// in a new encoder.
    fn hand_over(&self, encoder: wgpu::CommandEncoder, name: &'static str, timings: &mut Vec<(&'static str, f32)>) -> wgpu::CommandEncoder {
        if !(self.split || self.careful) || self.gpu.lost().is_some() {
            return encoder;
        }
        let begun = std::time::Instant::now();
        self.gpu.queue.submit(Some(encoder.finish()));
        if self.careful {
            self.gpu.finish();
            timings.push((name, begun.elapsed().as_secs_f32()));
        }
        self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Surfel World Frame") })
    }

    /// Puts a queue in order by way of the CPU, if frames are to be stable.
    fn sorted(&self, encoder: wgpu::CommandEncoder, queue: &wgpu::Buffer) -> wgpu::CommandEncoder {
        if !self.stable {
            return encoder;
        }
        let begin = || self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Surfel World Frame") });
        self.gpu.queue.submit(Some(encoder.finish()));
        let read = |size: u64| -> Vec<u32> {
            let staging = self.gpu.buffer("Queue Readback", size, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
            let mut encoder = begin();
            encoder.copy_buffer_to_buffer(queue, 0, &staging, 0, size);
            self.gpu.queue.submit(Some(encoder.finish()));
            staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            self.wait();
            bytemuck::cast_slice(&staging.slice(..).get_mapped_range()).to_vec()
        };
        let count = u64::from(read(16)[3]).min(QUEUE_CAPACITY);
        if count > 1 {
            let words = read(16 + count * 8);
            let mut entries: Vec<[u32; 2]> = words[4..].chunks_exact(2).map(|entry| [entry[0], entry[1]]).collect();
            entries.sort_unstable();
            self.gpu.queue.write_buffer(queue, 16, bytemuck::cast_slice(&entries));
        }
        begin()
    }

    /// Submits a frame and starts the asynchronous statistics readback.
    pub fn submit(&self, encoder: wgpu::CommandEncoder) {
        self.gpu.queue.submit(Some(encoder.finish()));
        let mut state = self.stats.state.lock().unwrap();
        if *state == ReadbackState::Pending && Arc::strong_count(&self.stats.state) == 1 {
            let shared = Arc::clone(&self.stats.state);
            drop(state);
            self.stats.staging.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                *shared.lock().unwrap() = if result.is_ok() { ReadbackState::Ready } else { ReadbackState::Idle };
            });
            state = self.stats.state.lock().unwrap();
        }
        drop(state);
    }

    fn collect_stats(&mut self) {
        let _ = self.gpu.device.poll(wgpu::PollType::Poll);
        let mut state = self.stats.state.lock().unwrap();
        if *state != ReadbackState::Ready {
            return;
        }
        {
            let mapped = self.stats.staging.slice(..).get_mapped_range();
            let words: &[u32] = bytemuck::cast_slice(&mapped[..STATS_WORDS as usize * 4]);
            let count = |slot: usize| words[slot * 4 + 3];
            let stage_ms = self.stats.queries.as_ref().map(|_| {
                let ticks: Vec<u64> = mapped[STATS_WORDS as usize * 4..]
                    .chunks_exact(8)
                    .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()))
                    .collect();
                std::array::from_fn(|i| ticks[i + 1].wrapping_sub(ticks[i]) as f32 * self.stats.period * 1.0e-6)
            });
            self.stats.latest = FrameStats {
                clusters: [count(0), count(1)],
                deferred: count(2),
                shadow_clusters: std::array::from_fn(|i| if self.quality.shadows { count(3 + i) } else { 0 }),
                stage_ms,
            };
        }
        self.stats.staging.unmap();
        *state = ReadbackState::Idle;
    }

    fn reset_queue(&self, encoder: &mut wgpu::CommandEncoder, queue: &wgpu::Buffer) {
        encoder.copy_buffer_to_buffer(&self.queues.templates, 0, queue, 0, 16);
    }

    fn reset_visible(&self, encoder: &mut wgpu::CommandEncoder, queue: &wgpu::Buffer) {
        encoder.copy_buffer_to_buffer(&self.queues.templates, 16, queue, 0, 16);
    }

    /// Breadth-first LOD selection. Starts from every root, or from `retry`.
    fn traverse(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: u32,
        occlusion: u64,
        groups: &TraversePair,
        retry: Option<(&wgpu::BindGroup, &wgpu::Buffer)>,
    ) {
        let stage = ((STAGE_OCCLUSION + occlusion) * UNIFORM_STRIDE) as u32;
        self.reset_queue(encoder, &self.queues.ping);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Traversal Roots"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &self.scene.bind_group, &[view]);
            if let Some((group, deferred)) = retry {
                pass.set_pipeline(&self.kernels.expand);
                pass.set_bind_group(1, group, &[stage]);
                pass.dispatch_workgroups_indirect(deferred, 0);
            } else {
                pass.set_pipeline(&self.kernels.seed);
                pass.set_bind_group(1, &groups.to_ping, &[stage]);
                // Rows of 1023 groups: the shader's row stride is 1023 * 64.
                let roots = if view == SEA_VIEW {
                    SEA_ROOTS
                } else if view == UNIFORM_STRIDE as u32 * (CLOUD_CASCADE as u32 + 1) {
                    self.clouds.len() as u32
                } else {
                    self.instance_count() + self.scene.root_tiles + self.snow_cells + SPRAY_CELLS + self.hole_points
                };
                let workgroups = roots.div_ceil(64);
                pass.dispatch_workgroups(workgroups.min(1023), workgroups.div_ceil(1023), 1);
            }
        }
        for level in 0..self.scene.traversal_levels {
            let (input, output, group) = if level % 2 == 0 {
                (&self.queues.ping, &self.queues.pong, &groups.to_pong)
            } else {
                (&self.queues.pong, &self.queues.ping, &groups.to_ping)
            };
            self.reset_queue(encoder, output);
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Traversal Level"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.kernels.expand);
            pass.set_bind_group(0, &self.scene.bind_group, &[view]);
            pass.set_bind_group(1, group, &[stage]);
            pass.dispatch_workgroups_indirect(input, 0);
        }
    }

    /// Draws the surfels of visible clusters. `stage` counts from `STAGE_SPLAT`.
    fn splat(
        &self, mut encoder: wgpu::CommandEncoder, view: u32, stage: u64, groups: &SplatGroups,
        timings: &mut Vec<(&'static str, f32)>,
    ) -> wgpu::CommandEncoder {
        let Some(kernel) = &self.kernels.splat else {
            return self.splat_stored(encoder, view, STAGE_SPLAT + stage, groups, None, timings);
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Splat Clusters"), timestamp_writes: None });
        pass.set_pipeline(kernel);
        pass.set_bind_group(0, &self.scene.bind_group, &[view]);
        pass.set_bind_group(1, &groups.direct, &[((STAGE_SPLAT + stage) * UNIFORM_STRIDE) as u32]);
        pass.dispatch_workgroups_indirect(&groups.clusters, 0);
        drop(pass);
        encoder
    }

    /// Sets surfels up, then draws them: first what the last frame showed, then
    /// what that does not hide. `cascade` is None for the camera's own views.
    fn splat_stored(
        &self, mut encoder: wgpu::CommandEncoder, view: u32, stage: u64, groups: &SplatGroups, cascade: Option<usize>,
        timings: &mut Vec<(&'static str, f32)>,
    ) -> wgpu::CommandEncoder {
        let names = match cascade {
            Some(cascade) => [
                ["set up shadows 0", "first shadows 0", "sort shadows 0"],
                ["set up shadows 1", "first shadows 1", "sort shadows 1"],
                ["set up shadows 2", "first shadows 2", "sort shadows 2"],
                ["set up shadows 3", "first shadows 3", "sort shadows 3"],
            ][cascade],
            None if view == SEA_VIEW => ["set up sea", "first sea", "sort sea"],
            None if stage == STAGE_SPLAT + 2 => ["set up hidden", "first hidden", "sort hidden"],
            None => ["set up", "first", "sort"],
        };
        let kernels = &self.kernels;
        let sizes = &self.targets.list_sizes;
        let run = |encoder: &mut wgpu::CommandEncoder, kernel: &wgpu::ComputePipeline, size: Option<(&wgpu::Buffer, u64)>| {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Splat Surfels"), timestamp_writes: None });
            pass.set_pipeline(kernel);
            pass.set_bind_group(0, &self.scene.bind_group, &[view]);
            pass.set_bind_group(1, &groups.stored, &[(stage * UNIFORM_STRIDE) as u32]);
            match size {
                Some((buffer, offset)) => pass.dispatch_workgroups_indirect(buffer, offset),
                None => pass.dispatch_workgroups(1, 1, 1),
            }
        };
        let tally = |encoder: &mut wgpu::CommandEncoder| {
            run(encoder, &kernels.tally, None);
            encoder.copy_buffer_to_buffer(&self.targets.lists, 0, sizes, 0, LIST_BYTES);
        };
        let draw = if cascade.is_some() { &kernels.draw_shadow } else { &kernels.draw_depth };
        encoder.clear_buffer(&self.targets.lists, 0, None);
        // Not every view has everything in it.
        let kinds = match cascade {
            Some(CLOUD_CASCADE) => 0..1,
            Some(1..) => 0..2,
            None if view == SEA_VIEW => 1..2,
            _ => 0..3,
        };
        for kernel in &kernels.gather[kinds.clone()] {
            run(&mut encoder, kernel, Some((&groups.clusters, 0)));
        }
        tally(&mut encoder);
        encoder = self.hand_over(encoder, names[0], timings);
        run(&mut encoder, draw, Some((sizes, LIST_FRESH)));
        encoder = self.hand_over(encoder, names[1], timings);
        let two_steps = self.quality.occlusion_culling && (cascade.is_some() || stage == STAGE_SPLAT + 1);
        if two_steps {
            match cascade {
                Some(cascade) => self.build_shadow_tiles(&mut encoder, cascade),
                None => self.build_hzb(&mut encoder),
            }
            for kernel in &kernels.recheck[kinds] {
                run(&mut encoder, kernel, Some((sizes, LIST_LATER)));
            }
            tally(&mut encoder);
            encoder = self.hand_over(encoder, names[2], timings);
            run(&mut encoder, draw, Some((sizes, LIST_FRESH)));
        }
        if cascade.is_none() {
            run(&mut encoder, &kernels.draw_identity, Some((sizes, LIST_ALL)));
            run(&mut encoder, &kernels.spilled_identity, Some((sizes, LIST_AGAIN)));
        }
        encoder
    }

    fn copy_shadow(&self, encoder: &mut wgpu::CommandEncoder, cascade: usize) {
        let near = self.quality.shadow_resolution;
        let (offset, size) = shadow_slice(cascade, near);
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.targets.shadows,
                layout: wgpu::TexelCopyBufferLayout { offset: offset as u64 * 4, bytes_per_row: Some(size * 4), rows_per_image: Some(size) },
            },
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: (cascade as u32 & 1) * near, y: (cascade as u32 >> 1) * near, z: 0 },
                ..self.targets.shadow_atlas.as_image_copy()
            },
            wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
    }

    fn build_shadow_tiles(&self, encoder: &mut wgpu::CommandEncoder, cascade: usize) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Shadow Tiles"),
            timestamp_writes: None,
        });
        let row = shadow_slice(cascade, self.quality.shadow_resolution).1.div_ceil(8);
        pass.set_pipeline(&self.kernels.shadow_tiles);
        for (level, size) in [row, row.div_ceil(4)].into_iter().enumerate() {
            pass.set_bind_group(0, &self.targets.tiles_group, &[((STAGE_TILES + (2 * cascade + level) as u64) * UNIFORM_STRIDE) as u32]);
            pass.dispatch_workgroups(size.div_ceil(8), size.div_ceil(8), 1);
        }
    }

    fn build_hzb(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Depth Pyramid"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.kernels.hzb);
        for level in 0..self.targets.hzb_count {
            let [_, width, height, _] = self.targets.hzb_levels[level];
            pass.set_bind_group(0, &self.targets.hzb_group, &[((STAGE_HZB + level as u64) * UNIFORM_STRIDE) as u32]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
    }

    /// Copies the packed image onto a swapchain texture. No draw call involved.
    pub fn copy_to_texture(&self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.targets.packed,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.targets.stride * 4),
                    rows_per_image: Some(self.targets.full[1]),
                },
            },
            texture.as_image_copy(),
            wgpu::Extent3d {
                width: self.targets.full[0].min(texture.width()),
                height: self.targets.full[1].min(texture.height()),
                depth_or_array_layers: 1,
            },
        );
    }

    /// Blocks until the last submitted frame is on the CPU as tight RGBA8.
    pub fn read_image(&self) -> Result<Vec<u8>, String> {
        let bytes = self.targets.stride as u64 * self.targets.full[1] as u64 * 4;
        let staging = self.gpu.buffer("Image Readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.targets.packed, 0, &staging, 0, bytes);
        self.gpu.queue.submit(Some(encoder.finish()));
        let (sender, receiver) = flume::bounded(1);
        staging.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.wait();
        receiver
            .recv()
            .map_err(|error| format!("image readback was dropped: {error}"))?
            .map_err(|error| format!("image readback failed: {error}"))?;
        let mapped = staging.slice(..).get_mapped_range();
        let row = self.targets.full[0] as usize * 4;
        Ok(mapped.chunks_exact(self.targets.stride as usize * 4).flat_map(|line| &line[..row]).copied().collect())
    }

    pub fn wait(&self) {
        let _ = self.gpu.device.poll(wgpu::PollType::wait());
    }
}

fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    kernel: &wgpu::ComputePipeline,
    groups: &[(&wgpu::BindGroup, &[u32])],
    size: [u32; 2],
) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(label),
        timestamp_writes: None,
    });
    pass.set_pipeline(kernel);
    for (index, (group, offsets)) in groups.iter().enumerate() {
        pass.set_bind_group(index as u32, *group, offsets);
    }
    pass.dispatch_workgroups(size[0], size[1], 1);
}

fn xyzw(v: Vec3, w: f32) -> [f32; 4] {
    [v.x, v.y, v.z, w]
}

/// Low-discrepancy sequence for the temporal jitter.
fn halton(mut index: u32, base: u32) -> f32 {
    let (mut fraction, mut result) = (1.0, 0.0);
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

/// Where a cascade's texels start in the shadow buffer, and how many it has to
/// a side.
fn shadow_slice(cascade: usize, resolution: u32) -> (u32, u32) {
    // Clouds have soft shadows, and need fewer texels than the ground.
    let own = if cascade == CLOUD_CASCADE { CLOUD_SHADOW_RESOLUTION.min((resolution * 5 / 8).next_multiple_of(64)) } else { resolution };
    (cascade as u32 * resolution * resolution, own)
}

/// Where a cascade's tiles start, in the buffer and in rows of the texture:
/// squares of 8 texels, then squares of 32.
fn shadow_tiles(cascade: usize, resolution: u32) -> [u32; 2] {
    (0..cascade).fold([0; 2], |[start, row], cascade| {
        let across = shadow_slice(cascade, resolution).1.div_ceil(8);
        [start + across.pow(2) + across.div_ceil(4).pow(2), row + across]
    })
}

/// Level k holds ceil(size / 2^(k+1)) texels, so no source texel is dropped.
fn hzb_layout(width: u32, height: u32) -> ([[u32; 4]; HZB_LEVELS], usize, u64) {
    let mut levels = [[0; 4]; HZB_LEVELS];
    let (mut offset, mut w, mut h) = (0, width, height);
    let mut count = 0;
    for level in &mut levels {
        (w, h) = (w.div_ceil(2), h.div_ceil(2));
        *level = [offset, w, h, 0];
        offset += w * h;
        count += 1;
        if w == 1 && h == 1 {
            break;
        }
    }
    (levels, count, offset as u64)
}

fn create_layouts(gpu: &Gpu) -> Layouts {
    use Slot::*;
    Layouts {
        scene: gpu.layout("World Scene", &[Uniform, DynamicUniform, Read, Read, Read, Read, RawTexture, Texture, Sampler, Read, Read]),
        traverse: gpu.layout("Traversal", &[DynamicUniform, Read, ReadWrite, ReadWrite, ReadWrite, Read]),
        splat: gpu.layout("Splat", &[DynamicUniform, Read, ReadWrite]),
        surfels: gpu.layout("Surfels", &[DynamicUniform, Read, ReadWrite, ReadWrite, RawTexture, ReadWrite, ReadWrite, ReadWrite]),
        hzb: gpu.layout("Depth Pyramid", &[Uniform, DynamicUniform, Read, ReadWrite, Read, DepthTarget]),
        resolve: gpu.layout("Resolve", &[Read, Read, Read, ReadWrite, Unused, DepthTarget]),
        resolve_sea: gpu.layout("Resolve Sea", &[Read, Read, Unused, Unused, ReadWrite]),
        sky_lut: gpu.layout("Sky LUT", &[Uniform, Unused, HdrTarget]),
        sky_ambient: gpu.layout("Sky Ambient", &[Uniform, ReadWrite, Unused, Texture, Sampler]),
        shade: gpu.layout("Lighting", &[
            Uniform, Uniform, Uniform, Read, RawTexture, Read, Texture, RawTexture, Texture, Sampler, ReadWrite, HdrTarget, Read, Read,
        ]),
        temporal: gpu.layout("Temporal", &[
            Unused, Uniform, Sampler, Texture, Texture, HdrTarget, Read, Unused, Unused, Unused, Uniform,
        ]),
        bloom_down: gpu.layout("Bloom Down", &[Unused, Unused, Sampler, Texture, Unused, HdrTarget, Unused, Read]),
        bloom_up: gpu.layout("Bloom Up", &[Unused, Uniform, Sampler, Texture, Texture, HdrTarget, Unused, Read]),
        present: gpu.layout("Present", &[
            Uniform, Uniform, Sampler, Texture, Texture, Unused, Unused, Read, ReadWrite, Texture, Uniform,
        ]),
    }
}

/// Lighting for surfaces, water and air. What a quality leaves out is left out
/// of the code: a question asked in every pixel costs time, and changes how
/// the rest is rounded.
fn shade_kernels(gpu: &Gpu, layouts: &Layouts, shade: &wgpu::ShaderModule, quality: &Quality) -> [wgpu::ComputePipeline; 3] {
    let constants = |entry: &str| match entry {
        "air" => ("SHAFTS", f64::from(u8::from(quality.shafts))),
        _ => ("REFLECTIONS", f64::from(u8::from(quality.reflections))),
    };
    ["surfaces", "water", "air"].map(|entry| gpu.kernel_with(shade, entry, &[&layouts.shade], &[constants(entry)]))
}

fn create_kernels(gpu: &Gpu, layouts: &Layouts, quality: &Quality) -> Kernels {
    let traverse = gpu.module("World Traversal", include_wesl!("world_traverse"));
    let splat32 = gpu.module("World Splat (32-bit)", include_wesl!("world_splat_32"));
    let hzb = gpu.module("World Depth Pyramid", include_wesl!("world_hzb"));
    let resolve = gpu.module("World Resolve", include_wesl!("world_resolve"));
    let sky = gpu.module("World Sky", include_wesl!("world_sky"));
    let shade = gpu.module("World Lighting", include_wesl!("world_shade"));
    let post = gpu.module("World Post", include_wesl!("world_post"));
    let splat = gpu.atomic64.then(|| {
        let splat64 = gpu.module("World Splat (64-bit)", include_wesl!("world_splat_64"));
        gpu.kernel(&splat64, "splat_visibility", &[&layouts.scene, &layouts.splat])
    });
    let surfels = |entry| gpu.kernel(&splat32, entry, &[&layouts.scene, &layouts.surfels]);
    Kernels {
        seed: gpu.kernel(&traverse, "seed", &[&layouts.scene, &layouts.traverse]),
        expand: gpu.kernel(&traverse, "expand", &[&layouts.scene, &layouts.traverse]),
        splat,
        gather: ["gather_assets", "gather_land", "gather_air"].map(surfels),
        recheck: ["recheck_assets", "recheck_land", "recheck_air"].map(surfels),
        tally: surfels("tally"),
        draw_shadow: surfels("draw_shadow"),
        draw_depth: surfels("draw_depth"),
        draw_identity: surfels("draw_identity"),
        spilled_identity: surfels("spilled_identity"),
        hzb: gpu.kernel(&hzb, "main", &[&layouts.hzb]),
        shadow_tiles: gpu.kernel(&hzb, "shadow_tiles", &[&layouts.hzb]),
        resolve: ["ground", "things"].map(|entry| gpu.kernel(&resolve, entry, &[&layouts.scene, &layouts.resolve])),
        resolve_sea: gpu.kernel(&resolve, "resolve_sea", &[&layouts.scene, &layouts.resolve_sea]),
        sky_lut: gpu.kernel(&sky, "build_lut", &[&layouts.sky_lut]),
        sky_ambient: gpu.kernel(&sky, "build_ambient", &[&layouts.sky_ambient]),
        shade: shade_kernels(gpu, layouts, &shade, quality),
        shade_module: shade,
        temporal: gpu.kernel(&post, "temporal", &[&layouts.temporal]),
        bloom_down: gpu.kernel(&post, "bloom_down", &[&layouts.bloom_down]),
        bloom_up: gpu.kernel(&post, "bloom_up", &[&layouts.bloom_up]),
        present: gpu.kernel(&post, "present", &[&layouts.present]),
    }
}

fn create_queues(gpu: &Gpu) -> Queues {
    let usage = wgpu::BufferUsages::STORAGE
        | wgpu::BufferUsages::INDIRECT
        | wgpu::BufferUsages::COPY_DST
        | wgpu::BufferUsages::COPY_SRC;
    let queue = |label: &str| gpu.buffer(label, QUEUE_BYTES, usage);
    let templates = gpu.buffer("Queue Templates", 32, wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST);
    gpu.queue.write_buffer(&templates, 0, bytemuck::bytes_of(&[0u32, 1, 1, 0, 256, 0, 1, 0]));
    Queues {
        ping: queue("Traversal Ping"),
        pong: queue("Traversal Pong"),
        visible: [queue("Visible Clusters"), queue("Disoccluded Clusters")],
        visible_shadow: queue("Shadow Clusters"),
        deferred: queue("Deferred Clusters"),
        scratch: gpu.buffer("Unused Queue", 64, usage),
        templates,
    }
}

fn upload_scene(
    gpu: &Gpu,
    layouts: &Layouts,
    world: &World,
    globals: &wgpu::Buffer,
    views: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
) -> Result<SceneBuffers, String> {
    let limit = gpu.device.limits().max_storage_buffer_binding_size as u64;
    // Room for whatever moves, and for last frame's copy of it.
    let mut records = world.instances.clone();
    records.resize(records.len() + 2 * MAX_LIVE, Instance::default());
    let bank = world.surfels.len().min(limit as usize / 16);
    let (low, high) = world.surfels.split_at(bank);
    let largest = size_of_val(high)
        .max(size_of_val(&records[..]))
        .max(size_of_val(&world.nodes[..])) as u64;
    if largest > limit {
        return Err(format!("World '{}' needs a {largest}-byte buffer; this adapter allows {limit}.", world.name));
    }
    let terrain = &world.terrain;
    let resolution = terrain.resolution as u32;
    let nodes = gpu.storage("Cluster Nodes", bytemuck::cast_slice(&world.nodes));
    let spare = [super::asset::PackedSurfel([0; 4])];
    let surfels = [
        gpu.storage("Packed Surfels", bytemuck::cast_slice(low)),
        gpu.storage("More Packed Surfels", bytemuck::cast_slice(if high.is_empty() { &spare } else { high })),
    ];
    let instances = gpu.storage("Instances", bytemuck::cast_slice(&records));
    let bounds = gpu.storage("Terrain Bounds", bytemuck::cast_slice(&terrain.bounds));
    let sand = gpu.storage("Sand", bytemuck::cast_slice(&terrain.sand.image()));
    let hermite = gpu.texture(
        "Terrain Hermite Patches", [resolution, resolution, 1], wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureUsages::TEXTURE_BINDING, Some(bytemuck::cast_slice(&terrain.hermite)),
    );
    let maps = gpu.texture(
        "Terrain Maps", [resolution, resolution * 2, 1], wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING, Some(bytemuck::cast_slice(&[&terrain.maps[..], &terrain.shore[..]].concat())),
    );
    let view_slot = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer: views,
        offset: 0,
        size: wgpu::BufferSize::new(size_of::<ViewUniform>() as u64),
    });
    let bind_group = gpu.bind("World Scene", &layouts.scene, &[
        (0, globals.as_entire_binding()),
        (1, view_slot),
        (2, nodes.as_entire_binding()),
        (3, surfels[0].as_entire_binding()),
        (9, surfels[1].as_entire_binding()),
        (4, instances.as_entire_binding()),
        (5, bounds.as_entire_binding()),
        (6, wgpu::BindingResource::TextureView(&hermite)),
        (7, wgpu::BindingResource::TextureView(&maps)),
        (8, wgpu::BindingResource::Sampler(sampler)),
        (10, sand.as_entire_binding()),
    ]);
    let mut bound_levels = [[0u32; 4]; 3];
    for (index, &offset) in terrain.bound_levels.iter().enumerate() {
        bound_levels[index / 4][index % 4] = offset;
    }
    let tiles = (terrain.size / terrain.root_tile()).round() as u32;
    let terrain_levels = (terrain.root_tile() / terrain.smallest_cell()).log2().ceil() as usize + 1;
    let asset_levels = world.assets.iter().map(|asset| asset.depth).max().unwrap_or(1);
    Ok(SceneBuffers {
        nodes,
        surfels,
        bank,
        instances,
        sand,
        bind_group,
        scenery: world.instances.len() as u32,
        clouds: world.clouds.clone(),
        heavens: world.heavens.clone(),
        root_tiles: tiles * tiles,
        terrain: [terrain.size, terrain.texel(), resolution as f32, terrain.root_tile()],
        smallest_cell: terrain.smallest_cell(),
        bound_levels,
        grass_distance: world.grass_distance,
        pools: tidepool::uniform(&terrain.pools),
        traversal_levels: terrain_levels.max(asset_levels).max(SEA_LEVELS + 1),
    })
}

struct SharedBindings<'a> {
    globals: &'a wgpu::Buffer,
    views: &'a wgpu::Buffer,
    cascades: &'a wgpu::Buffer,
    stages: &'a wgpu::Buffer,
    ambient: &'a wgpu::Buffer,
    sky: &'a wgpu::TextureView,
    overlay: &'a wgpu::TextureView,
    linear_clamp: &'a wgpu::Sampler,
}

fn create_targets(
    gpu: &Gpu,
    layouts: &Layouts,
    queues: &Queues,
    shared: &SharedBindings<'_>,
    width: u32,
    height: u32,
    quality: &Quality,
) -> Result<Targets, String> {
    let (full, shadow_resolution) = ([width, height], quality.shadow_resolution);
    let [width, height] = full.map(|size| (size as f32 * quality.scale).round().max(1.0) as u32);
    let limits = gpu.device.limits();
    let pixel_count = width as u64 * height as u64;
    // The clouds' cascade comes last and has a size of its own.
    let (last, own) = shadow_slice(CASCADES - 1, shadow_resolution);
    let shadow_bytes = (last as u64 + (own as u64).pow(2)) * 4;
    if full.contains(&0) || full[0].max(full[1]) > limits.max_texture_dimension_2d
        || (pixel_count * 16).max(shadow_bytes) > limits.max_storage_buffer_binding_size as u64
    {
        return Err(format!("A {width}x{height} surfel world does not fit this adapter's limits."));
    }
    let stride = full[0].next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 4);
    let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
    let pixels = gpu.buffer("Visibility Buffer", pixel_count * 8, storage);
    let water = gpu.buffer("Sea Layer", pixel_count * 8, storage);
    let gbuffer = gpu.buffer("Surfel G-Buffer", pixel_count * 16, storage);
    let light = gpu.buffer("Unfinished Light", pixel_count * 16, storage);
    let shadows = gpu.buffer("Shadow Cascades", shadow_bytes, storage | wgpu::BufferUsages::COPY_SRC);
    let across = shadow_resolution + shadow_resolution.max(CLOUD_SHADOW_RESOLUTION);
    let shadow_atlas = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Shadow Atlas"),
        size: wgpu::Extent3d { width: across, height: across, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let depths = gpu.texture("Depth", [width, height, 1], wgpu::TextureFormat::R32Float,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING, None);
    let packed = gpu.buffer("Packed Image", stride as u64 * full[1] as u64 * 4, storage | wgpu::BufferUsages::COPY_SRC);
    let (hzb_levels, hzb_count, hzb_texels) = hzb_layout(width, height);
    let hzb = gpu.buffer("Depth Pyramid", hzb_texels * 4, storage);
    let near = |label: &str, w: u32, h: u32| gpu.texture(label, [w, h, 1], wgpu::TextureFormat::R32Float,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING, None);
    let hzb_near = near("Near Depth Pyramid", width.div_ceil(8) + width.div_ceil(32), height.div_ceil(8));
    let [count, row] = shadow_tiles(CASCADES, shadow_resolution);
    let tiles = gpu.buffer("Shadow Tiles", count as u64 * 4, storage);
    let widest = shadow_resolution.max(CLOUD_SHADOW_RESOLUTION);
    let tiles_near = near("Near Shadow Tiles", widest.div_ceil(8) + widest.div_ceil(32), row);
    let lists = gpu.buffer("Surfel Lists", LIST_BYTES, storage | wgpu::BufferUsages::COPY_SRC);
    let list_sizes = gpu.buffer("Surfel List Sizes", LIST_BYTES, wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST);
    // Surfels that find no room are drawn all the same, only slower.
    let room = (pixel_count * 2).clamp(700_000, 1_400_000);
    let records = gpu.buffer("Stored Surfels", room * 48, storage);
    let postponed = gpu.buffer("Postponed Surfels", room * 16, storage);

    let hdr_usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
    let hdr = |label: &str, w: u32, h: u32| gpu.texture(label, [w, h, 1], HDR, hdr_usage, None);
    let lit = hdr("Lit Scene", width, height);
    let history = [hdr("History A", width, height), hdr("History B", width, height)];
    let bloom_sizes: Vec<[u32; 2]> = (0..BLOOM_LEVELS)
        .map(|level| [(width >> (level + 1)).max(1), (height >> (level + 1)).max(1)])
        .collect();
    let down: Vec<_> = bloom_sizes.iter().map(|&[w, h]| hdr("Bloom Down", w, h)).collect();
    let up: Vec<_> = bloom_sizes[..BLOOM_LEVELS - 1].iter().map(|&[w, h]| hdr("Bloom Up", w, h)).collect();

    use wgpu::BindingResource::{Sampler, TextureView};
    let slot = |buffer, index: u64, size: usize| wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset: index * UNIFORM_STRIDE,
        size: wgpu::BufferSize::new(size as u64),
    });
    let stage = |index| slot(shared.stages, index, 16);
    let main_view = slot(shared.views, 0, size_of::<ViewUniform>());

    let traverse = |input: &wgpu::Buffer, output: &wgpu::Buffer, visible: &wgpu::Buffer, deferred: &wgpu::Buffer| {
        gpu.bind("Traversal", &layouts.traverse, &[
            (0, stage(0)),
            (1, input.as_entire_binding()),
            (2, output.as_entire_binding()),
            (3, visible.as_entire_binding()),
            (4, deferred.as_entire_binding()),
            (5, hzb.as_entire_binding()),
        ])
    };
    let pair = |visible: &wgpu::Buffer, deferred: &wgpu::Buffer| TraversePair {
        to_ping: traverse(&queues.pong, &queues.ping, visible, deferred),
        to_pong: traverse(&queues.ping, &queues.pong, visible, deferred),
    };
    let traverse_groups = TraverseGroups {
        shadow: pair(&queues.visible_shadow, &queues.scratch),
        first: pair(&queues.visible[0], &queues.deferred),
        second: pair(&queues.visible[1], &queues.scratch),
        retry: traverse(&queues.deferred, &queues.ping, &queues.visible[1], &queues.scratch),
    };
    let splat = |visible: &wgpu::Buffer, target: &wgpu::Buffer, farthest: &wgpu::TextureView| {
        let shared = [(0, slot(shared.stages, 0, 32)), (1, visible.as_entire_binding()), (2, target.as_entire_binding())];
        let own = [
            (3, target.as_entire_binding()),
            (4, TextureView(farthest)),
            (5, lists.as_entire_binding()),
            (6, records.as_entire_binding()),
            (7, postponed.as_entire_binding()),
        ];
        SplatGroups {
            clusters: visible.clone(),
            direct: gpu.bind("Splat", &layouts.splat, &shared),
            stored: gpu.bind("Surfels", &layouts.surfels, &[&shared[..], &own[..]].concat()),
        }
    };
    let shade = |past: &wgpu::TextureView| {
        gpu.bind("Lighting", &layouts.shade, &[
            (0, shared.globals.as_entire_binding()),
            (1, main_view.clone()),
            (2, shared.cascades.as_entire_binding()),
            (3, gbuffer.as_entire_binding()),
            (4, TextureView(&shadow_atlas.create_view(&Default::default()))),
            (7, TextureView(&depths)),
            (5, shared.ambient.as_entire_binding()),
            (6, TextureView(shared.sky)),
            (8, TextureView(past)),
            (9, Sampler(shared.linear_clamp)),
            (11, TextureView(&lit)),
            (10, light.as_entire_binding()),
            (12, pixels.as_entire_binding()),
            (13, water.as_entire_binding()),
        ])
    };
    let temporal = |past: &wgpu::TextureView, next: &wgpu::TextureView| {
        gpu.bind("Temporal", &layouts.temporal, &[
            (1, main_view.clone()),
            (2, Sampler(shared.linear_clamp)),
            (3, TextureView(&lit)),
            (4, TextureView(past)),
            (5, TextureView(next)),
            (6, gbuffer.as_entire_binding()),
            (10, stage(STAGE_TEMPORAL)),
        ])
    };
    let bloom_down = |from: &wgpu::TextureView, to: &wgpu::TextureView| {
        gpu.bind("Bloom Down", &layouts.bloom_down, &[
            (2, Sampler(shared.linear_clamp)),
            (3, TextureView(from)),
            (5, TextureView(to)),
            (7, shared.ambient.as_entire_binding()),
        ])
    };
    let bloom_chain = |start: &wgpu::TextureView| -> Vec<wgpu::BindGroup> {
        (0..BLOOM_LEVELS)
            .map(|level| bloom_down(if level == 0 { start } else { &down[level - 1] }, &down[level]))
            .collect()
    };
    let bloom_up_groups = (0..BLOOM_LEVELS - 1)
        .rev()
        .map(|level| {
            let coarser = if level == BLOOM_LEVELS - 2 { &down[level + 1] } else { &up[level + 1] };
            gpu.bind("Bloom Up", &layouts.bloom_up, &[
                (1, main_view.clone()),
                (7, shared.ambient.as_entire_binding()),
                (2, Sampler(shared.linear_clamp)),
                (3, TextureView(coarser)),
                (4, TextureView(&down[level])),
                (5, TextureView(&up[level])),
            ])
        })
        .collect();
    let present = |image: &wgpu::TextureView| {
        gpu.bind("Present", &layouts.present, &[
            (0, shared.globals.as_entire_binding()),
            (1, main_view.clone()),
            (2, Sampler(shared.linear_clamp)),
            (3, TextureView(image)),
            (4, TextureView(&up[0])),
            (7, shared.ambient.as_entire_binding()),
            (8, packed.as_entire_binding()),
            (9, TextureView(shared.overlay)),
            (10, stage(STAGE_PRESENT)),
        ])
    };
    // Frame parity p writes history[p] and reads history[1 - p].
    Ok(Targets {
        width,
        height,
        full,
        stride,
        traverse_groups,
        splat_main: [splat(&queues.visible[0], &pixels, &hzb_near), splat(&queues.visible[1], &pixels, &hzb_near)],
        splat_shadow: splat(&queues.visible_shadow, &shadows, &tiles_near),
        splat_sea: splat(&queues.visible_shadow, &water, &hzb_near),
        hzb_group: gpu.bind("Depth Pyramid", &layouts.hzb, &[
            (0, shared.globals.as_entire_binding()),
            (1, slot(shared.stages, 0, 32)),
            (2, pixels.as_entire_binding()),
            (3, hzb.as_entire_binding()),
            (4, shadows.as_entire_binding()),
            (5, TextureView(&hzb_near)),
        ]),
        tiles_group: gpu.bind("Shadow Tiles", &layouts.hzb, &[
            (0, shared.globals.as_entire_binding()),
            (1, slot(shared.stages, 0, 32)),
            (2, pixels.as_entire_binding()),
            (3, tiles.as_entire_binding()),
            (4, shadows.as_entire_binding()),
            (5, TextureView(&tiles_near)),
        ]),
        lists,
        list_sizes,
        resolve_group: gpu.bind("Resolve", &layouts.resolve, &[
            (0, pixels.as_entire_binding()),
            (1, queues.visible[0].as_entire_binding()),
            (2, queues.visible[1].as_entire_binding()),
            (3, gbuffer.as_entire_binding()),
            (5, TextureView(&depths)),
        ]),
        resolve_sea_group: gpu.bind("Resolve Sea", &layouts.resolve_sea, &[
            (0, pixels.as_entire_binding()),
            (1, queues.visible_shadow.as_entire_binding()),
            (4, water.as_entire_binding()),
        ]),
        shade_groups: [shade(&history[1]), shade(&history[0])],
        temporal_groups: [temporal(&history[1], &history[0]), temporal(&history[0], &history[1])],
        present_groups: [present(&history[0]), present(&history[1])],
        bloom_down_groups: [bloom_chain(&history[0]), bloom_chain(&history[1])],
        bloom_up_groups,
        bloom_sizes,
        pixels,
        water,
        shadows,
        shadow_atlas,
        packed,
        hzb_levels,
        hzb_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn uniform_layouts_match_the_shaders() {
        assert_eq!(size_of::<ViewUniform>(), 13 * 16);
        assert_eq!(offset_of!(ViewUniform, size), 8 * 16);
        assert_eq!(offset_of!(ViewUniform, flags), 12 * 16);
        assert_eq!(size_of::<GlobalUniform>(), (14 + 3 + HZB_LEVELS + MAX_LIGHTS + tidepool::MAX_POOLS + 4 + 2 + 3 * holes::MAX_POINTS + 1) * 16);
        assert!(size_of::<ViewUniform>() as u64 <= UNIFORM_STRIDE);
    }

    #[test]
    fn the_tide_rises_twice_a_day_unless_it_is_set() {
        let level = |hour: f32| Environment { hour, ..Environment::default() }.sea_level();
        assert!((level(4.0) - 0.45).abs() < 1.0e-3 && (level(16.0) - 0.45).abs() < 1.0e-3);
        assert!((level(10.0) + 0.45).abs() < 1.0e-3 && (level(22.0) + 0.45).abs() < 1.0e-3);
        assert!((level(0.0) - level(24.0)).abs() < 1.0e-3);
        assert_eq!(Environment { tide: Some(0.2), ..Environment::default() }.sea_level(), 0.2);
    }

    #[test]
    fn every_shader_parses_and_validates_without_a_gpu() {
        use wgpu::naga::{front::wgsl, valid::{Capabilities, ValidationFlags, Validator}};
        for (name, source) in [
            ("traverse", include_wesl!("world_traverse")),
            ("splat 64", include_wesl!("world_splat_64")),
            ("splat 32", include_wesl!("world_splat_32")),
            ("hzb", include_wesl!("world_hzb")),
            ("resolve", include_wesl!("world_resolve")),
            ("sky", include_wesl!("world_sky")),
            ("shade", include_wesl!("world_shade")),
            ("post", include_wesl!("world_post")),
        ] {
            let module = wgsl::parse_str(source)
                .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
            let mut capabilities = Capabilities::empty();
            if name == "splat 64" {
                capabilities |= Capabilities::SHADER_INT64 | Capabilities::SHADER_INT64_ATOMIC_MIN_MAX;
            }
            Validator::new(ValidationFlags::all(), capabilities)
                .validate(&module)
                .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        }
    }

    /// Feet stand on `Terrain::surface`; the shaders draw `terrain_surface`.
    #[test]
    fn collision_ground_is_the_ground_that_is_drawn() {
        use crate::world::{noise::Rng, scenes::Scene, terrain::Terrain};
        let Ok(gpu) = async_std::task::block_on(Gpu::new(&Gpu::instance(), None, false)) else {
            println!("SKIPPED: no Vulkan device");
            return;
        };
        let mut world = World::build(&Scene::Stress(1), 3).unwrap();
        world.terrain = Terrain::generate(7, 512, 1024.0);
        // Holes and heaps in the sand have to agree as well.
        let mut spade = Rng::new(2);
        let mut dug: Vec<(f32, f32)> = Vec::new();
        while dug.len() < 12 {
            let (x, z) = (spade.signed() * 500.0, spade.signed() * 500.0);
            let load = world.terrain.sand.dig(&world.terrain, x, z, 0.5, 0.3);
            if load.grains > 0 {
                world.terrain.sand.heap(x + 1.0, z, 0.3, load);
                dug.push((x, z));
            }
        }
        let source = include_wesl!("world_resolve");
        let name = source
            .split("fn ")
            .find_map(|part| part.split('(').next().filter(|name| name.ends_with("terrain_surface")))
            .unwrap();
        let probe = format!(
            "{source}\n@group(1) @binding(0) var<storage, read_write> probes: array<vec4<f32>>;
            @compute @workgroup_size(64) fn probe(@builtin(global_invocation_id) id: vec3<u32>) {{
                probes[id.x] = vec4<f32>({name}(probes[id.x].xy, 0.0), 0.0);
            }}"
        );
        let mut renderer = WorldRenderer::new(gpu, &world, 64, 64, Quality::default()).unwrap();
        let encoder = renderer.render(&world.camera, &Environment::default(), &Live::default(), false);
        renderer.submit(encoder);

        // Where the coast is; the noise inland is older than this test.
        let mut rng = Rng::new(1);
        let mut points: Vec<[f32; 4]> = Vec::new();
        while points.len() < 64 * 200 {
            let (x, z) = (rng.signed() * 500.0, rng.signed() * 500.0);
            let height = world.terrain.height(x, z);
            if world.terrain.zones(x, z, height)[..3].iter().any(|zone| *zone > 0.0) {
                points.push([x, z, 0.0, 0.0]);
            }
        }
        for (index, point) in points.iter_mut().enumerate().filter(|(index, _)| index % 4 == 0) {
            let (x, z) = dug[index / 4 % dug.len()];
            *point = [x + 0.5 + rng.signed() * 1.2, z + rng.signed() * 0.7, 0.0, 0.0];
        }
        let gpu = &renderer.gpu;
        let size = size_of_val(&points[..]) as u64;
        let buffer = gpu.buffer("Probes", size, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC);
        gpu.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&points));
        let layout = gpu.layout("Probes", &[Slot::ReadWrite]);
        let kernel = gpu.kernel(&gpu.module("Probe", &probe), "probe", &[&create_layouts(gpu).scene, &layout]);
        let group = gpu.bind("Probes", &layout, &[(0, buffer.as_entire_binding())]);
        let staging = gpu.buffer("Probe Readback", size, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        dispatch(&mut encoder, "Probe", &kernel, &[(&renderer.scene.bind_group, &[0]), (&group, &[])], [200, 1]);
        encoder.copy_buffer_to_buffer(&buffer, 0, &staging, 0, size);
        gpu.queue.submit(Some(encoder.finish()));
        staging.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
        renderer.wait();
        let mapped = staging.slice(..).get_mapped_range();
        let drawn: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
        let mut errors: Vec<f32> = points.iter().zip(drawn).map(|(p, q)| (world.terrain.surface(p[0], p[1]).0 - q[0]).abs()).collect();
        errors.sort_by(f32::total_cmp);
        let part = |share: f32| errors[(errors.len() as f32 * share) as usize];
        println!("half within {}, 99% within {}, worst {}", part(0.5), part(0.99), part(0.9999));
        // On the very edge of a ledge rounding decides which side a point is on.
        assert!(part(0.99) < 0.02, "99% within {}", part(0.99));
    }

    #[test]
    fn depth_pyramid_levels_are_contiguous_and_end_at_one_texel() {
        for (width, height) in [(1280, 720), (1, 1), (333, 97), (4096, 2160)] {
            let (levels, count, texels) = hzb_layout(width, height);
            let mut expected = 0;
            for level in &levels[..count] {
                assert_eq!(level[0], expected);
                expected += level[1] * level[2];
            }
            assert_eq!(expected as u64, texels);
            assert_eq!(levels[count - 1][1..3], [1, 1]);
        }
    }

    #[test]
    fn seasons_cycle_from_leaf_to_bare_to_leaf() {
        let look = |season| Environment { season, ..Environment::default() }.season_look();
        assert!(look(0.0).leaves > 0.99 && look(0.0).snow < 0.01 && look(0.0).autumn < 0.01);
        assert!(look(1.0).autumn > 0.8 && look(1.0).leaves > 0.9);
        assert!(look(2.1).snow > 0.99 && look(2.1).leaves < 0.1);
        assert!(look(3.2).spring > 0.9 && look(3.2).leaves > 0.99);
        assert!((look(3.999).leaves - look(0.0).leaves).abs() < 0.01);
    }

    #[test]
    fn the_sun_rises_at_six_and_sets_at_eighteen() {
        let sun = |hour| Environment { hour, ..Environment::default() }.sun_direction().y;
        assert!(sun(6.0).abs() < 0.02 && sun(18.0).abs() < 0.02);
        assert!(sun(12.0) > 0.7 && sun(0.0) < -0.7);
    }
}
