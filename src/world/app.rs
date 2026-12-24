//! Front end of the surfel world: an interactive window, plus headless
//! screenshots, frame sequences and benchmarks.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod, Scancode};
use sdl2::mouse::MouseButton;

use crate::geometry::implicit::Vec3;
use crate::graphics::hud::glyph;
use super::asset::SurfelAsset;
use super::boat::Rehearsal;
use super::camera::Camera;
use super::collide::Shape;
use super::gpu::Gpu;
use super::play::{Play, Tour};
use super::player::{Controls, Gait};
use super::renderer::{DebugView, Environment, FrameStats, Live, Quality, WorldRenderer, MAX_LIGHTS, OVERLAY_SIZE, STAGES};
use super::scenes::{Scene, World};
use super::settings::{self, Choice, Pace, KNOBS};

pub const USAGE: &str = "\
Surfel world: a GPU-driven, triangle-free landscape.

  cargo run --release --bin world -- [key=value ...]

Scene
  scene=island|grow|stress:N|oak|birch|spruce|willow|cherry|snag|bush|
        pine|maple|cypress|beech|ancient
  seed=7            procedural seed
Environment (each accepts a..b, animated across frames=N)
  time=10 (seconds the wind and waves have been running, for shot and movie)
  hour=16.4  season=0..4 (0 summer, 1 autumn, 2 winter, 3 spring)
  wind=0.45  clouds=0.55  fog=0.0022  tide=0.3 (metres; follows the hour)  age=1 (scene=grow)
Camera
  at=x,y,z  look=x,y,z  fov=62  orbit=a..b (degrees around the look point)
Character
  hero=on|off       show the character in headless images (always there in the window)
  study=walk|run|sprint|jump|slash|face|rest|row  (at= and look= say where;
                    row: push the boat out, climb in and row; wait= skips ahead)
                      film her moving, up close: with frames=N movie=DIR;
                    view it from orbit=degrees
  tour=a..b         film the scripted tour between two moments (seconds):
                    tea, sword practice, a giant leap, a surge
                    and a flight
Output
  size=1280x720
  shot=out.png      render headlessly and save one image
  frames=N movie=DIR   save N numbered images
  wait=SECONDS      let the animals live this long before the first image
  bench=N           time N headless frames
Quality and debugging
  preset=minimum|low|medium|high|ultra
                    the lower, the faster; put it before other quality options
  target=60         frames per second to keep: draws a smaller picture with
                    larger surfels while there is no time for more, and says
                    so in the panel. 0 never does
  scale=1.0         share of the window's width and height really drawn; the
                    rest is enlarged. Older GPUs lower it in full screen
  lod=1.0           target surfel radius in pixels
  shadow=1536       shadow cascade resolution
  shadow_every=1    frames from one drawing of the near shadows to the next
  grass_distance=1  share of the distance grass is drawn to
  lamps=48          lanterns and fireflies that give light
  flakes=1          share of the snowflakes and the spray
  shafts=off reflections=off
                    no shadows in the haze; only the sky in water and mirrors
  debug=clusters|surfels|normals|albedo|occlusion
  occlusion=off shadows=off grass=off temporal=off atomic64=off vsync=off
  split=off         hand the GPU whole frames instead of one stage at a time
  careful=on        with bench: wait after each stage and time it on its own
  stable=on         the same picture every time, slowly; for comparing pixels
  settle=24         frames drawn before each saved image
Any option can be kept in a .env file as WORLD_NAME, e.g. WORLD_PRESET=low";

/// A constant, or a value swept across a frame sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sweep(f32, f32);

impl Sweep {
    fn parse(text: &str) -> Result<Self, String> {
        let number = |part: &str| {
            part.parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| format!("'{text}' is not a number or a..b range"))
        };
        Ok(match text.split_once("..") {
            Some((from, to)) => Self(number(from)?, number(to)?),
            None => {
                let value = number(text)?;
                Self(value, value)
            }
        })
    }

    fn at(self, t: f32) -> f32 {
        self.0 + (self.1 - self.0) * t
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    scene: Scene,
    seed: u64,
    size: (u32, u32),
    hour: Sweep,
    season: Sweep,
    wind: Sweep,
    clouds: Sweep,
    fog: Sweep,
    tide: Option<Sweep>,
    time: f32,
    age: Sweep,
    orbit: Sweep,
    position: Option<Vec3>,
    look: Option<Vec3>,
    fov: Option<f32>,
    shot: Option<PathBuf>,
    movie: Option<PathBuf>,
    frames: u32,
    bench: Option<u32>,
    hero: bool,
    wait: f32,
    study: Option<String>,
    tour: Option<Sweep>,
    quality: Quality,
    debug: DebugView,
    atomic64: bool,
    vsync: bool,
    /// Each stage of a frame is submitted on its own.
    split: bool,
    stable: bool,
    careful: bool,
    /// Frames drawn before each saved image.
    settle: u32,
    /// Size or quality were asked for, so they are not ours to choose.
    tuned: bool,
    /// The preset that `quality` started from.
    preset: &'static str,
    /// Frames per second to keep by lowering the quality, 0 for never.
    target: u32,
}

impl Default for Options {
    fn default() -> Self {
        let environment = Environment::default();
        let fixed = |value| Sweep(value, value);
        Self {
            scene: Scene::Island,
            seed: 7,
            size: (1280, 720),
            hour: fixed(environment.hour),
            season: fixed(environment.season),
            wind: fixed(environment.wind),
            clouds: fixed(environment.cloudiness),
            fog: fixed(environment.fog),
            tide: None,
            time: 10.0,
            age: fixed(1.0),
            orbit: fixed(0.0),
            position: None,
            look: None,
            fov: None,
            shot: None,
            movie: None,
            frames: 1,
            bench: None,
            hero: false,
            wait: 0.0,
            study: None,
            tour: None,
            quality: Quality::default(),
            debug: DebugView::None,
            atomic64: true,
            vsync: true,
            split: true,
            stable: false,
            careful: false,
            settle: 24,
            tuned: false,
            preset: "high",
            target: 0,
        }
    }
}

impl Options {
    /// Parses `key=value` arguments. `Ok(None)` means the user asked for help.
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut options = Self::default();
        for argument in arguments {
            if ["help", "-h", "--help"].contains(&argument.as_str()) {
                return Ok(None);
            }
            let (key, value) = argument
                .split_once('=')
                .ok_or_else(|| format!("Expected key=value, got '{argument}'."))?;
            options.set(key, value).map_err(|error| format!("{key}: {error}"))?;
        }
        if options.movie.is_some() && options.frames < 2 {
            return Err("movie=DIR also needs frames=N with N of at least 2.".to_owned());
        }
        if options.study.is_some() {
            if options.movie.is_none() {
                return Err("study=MOVEMENT also needs movie=DIR and frames=N.".to_owned());
            }
            if options.shot.is_some() || options.bench.is_some() || options.tour.is_some() {
                return Err("study can't be combined with shot, bench or tour.".to_owned());
            }
        }
        Ok(Some(options))
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        fn integer<T: std::str::FromStr + PartialOrd>(text: &str, low: T, high: T) -> Result<T, String> {
            text.parse()
                .ok()
                .filter(|number| *number >= low && *number <= high)
                .ok_or_else(|| format!("'{text}' is out of range"))
        }
        fn switch(text: &str) -> Result<bool, String> {
            match text {
                "on" | "true" | "1" => Ok(true),
                "off" | "false" | "0" => Ok(false),
                _ => Err(format!("expected on or off, got '{text}'")),
            }
        }
        fn point(text: &str) -> Result<Vec3, String> {
            let parts: Option<Vec<f32>> = text.split(',').map(|part| part.parse().ok()).collect();
            match parts.as_deref() {
                Some(&[x, y, z]) if x.is_finite() && y.is_finite() && z.is_finite() => Ok(Vec3::new(x, y, z)),
                _ => Err(format!("expected x,y,z, got '{text}'")),
            }
        }
        let positive = |text: &str, low: f32, high: f32| {
            text.parse::<f32>()
                .ok()
                .filter(|number| (low..=high).contains(number))
                .ok_or_else(|| format!("expected a number from {low} to {high}, got '{text}'"))
        };
        self.tuned |= ["size", "preset", "lod", "scale", "shadow", "shadows"].contains(&key);
        match key {
            "scene" => self.scene = Scene::parse(value)?,
            "seed" => self.seed = integer(value, 0, u32::MAX as u64)?,
            "size" => {
                let (width, height) = value.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
                self.size = (integer(width, 16, 16_384)?, integer(height, 16, 16_384)?);
            }
            "hour" => self.hour = Sweep::parse(value)?,
            "season" => self.season = Sweep::parse(value)?,
            "wind" => self.wind = Sweep::parse(value)?,
            "clouds" => self.clouds = Sweep::parse(value)?,
            "fog" => self.fog = Sweep::parse(value)?,
            "time" => {
                self.time = value.parse().ok().filter(|time| (1.0..=3600.0).contains(time)).ok_or("expected 1..3600 seconds")?;
            }
            "tide" => {
                let tide = Sweep::parse(value)?;
                if tide.0.abs().max(tide.1.abs()) > 1.0 {
                    return Err("expected metres within -1..1".to_owned());
                }
                self.tide = Some(tide);
            }
            "age" => self.age = Sweep::parse(value)?,
            "orbit" => self.orbit = Sweep::parse(value)?,
            "at" => self.position = Some(point(value)?),
            "look" => self.look = Some(point(value)?),
            "fov" => self.fov = Some(positive(value, 5.0, 140.0)?),
            "shot" => self.shot = Some(value.into()),
            "movie" => self.movie = Some(value.into()),
            "frames" => self.frames = integer(value, 1, 100_000)?,
            "bench" => self.bench = Some(integer(value, 1, 100_000)?),
            "hero" => self.hero = switch(value)?,
            "wait" => self.wait = positive(value, 0.0, 600.0)?,
            "study" => match value {
                "walk" | "run" | "sprint" | "jump" | "slash" | "face" | "rest" | "row" => (self.study, self.hero) = (Some(value.to_owned()), true),
                _ => return Err(format!("unknown movement '{value}'")),
            },
            "tour" => {
                let sweep = Sweep::parse(value)?;
                if sweep.0 < 0.0 || sweep.1 < sweep.0 || sweep.1 > 600.0 {
                    return Err("expected seconds within 0..600".to_owned());
                }
                self.tour = Some(sweep);
            }
            "preset" => {
                let known = settings::PRESETS.into_iter().find_map(|name| Some((name, settings::preset(name).filter(|_| name == value)?)));
                (self.preset, self.quality) = known.ok_or_else(|| format!("expected minimum, low, medium, high or ultra, got '{value}'"))?;
            }
            "scale" => self.quality.scale = positive(value, 0.2, 1.0)?,
            "lod" => self.quality.lod_pixels = positive(value, 0.1, 64.0)?,
            "shadow" => self.quality.shadow_resolution = integer(value, 64, 8192)?,
            "occlusion" => self.quality.occlusion_culling = switch(value)?,
            "shadows" => self.quality.shadows = switch(value)?,
            "grass" => self.quality.grass = switch(value)?,
            "grass_distance" => self.quality.grass_distance = positive(value, 0.1, 1.0)?,
            "shadow_every" => self.quality.shadow_every = integer(value, 1, 8)?,
            "lamps" => self.quality.lamps = integer(value, 0, MAX_LIGHTS as u32)?,
            "shafts" => self.quality.shafts = switch(value)?,
            "reflections" => self.quality.reflections = switch(value)?,
            "flakes" => self.quality.flakes = positive(value, 0.0, 1.0)?,
            "temporal" => self.quality.temporal = switch(value)?,
            "atomic64" => self.atomic64 = switch(value)?,
            "target" => self.target = integer(value, 0, 1000)?,
            "vsync" => self.vsync = switch(value)?,
            "split" => self.split = switch(value)?,
            "stable" => self.stable = switch(value)?,
            "careful" => self.careful = switch(value)?,
            "settle" => self.settle = integer(value, 1, 1000)?,
            "debug" => {
                self.debug = match value {
                    "clusters" => DebugView::Clusters,
                    "surfels" => DebugView::Surfels,
                    "normals" => DebugView::Normals,
                    "albedo" => DebugView::Albedo,
                    "occlusion" => DebugView::Occlusion,
                    _ => return Err(format!("unknown view '{value}'")),
                }
            }
            _ => return Err("unknown option; run with 'help' for the list".to_owned()),
        }
        Ok(())
    }

    fn choice(&self) -> Choice {
        Choice { preset: self.preset, quality: self.quality, target: self.target }
    }

    fn headless(&self) -> bool {
        self.shot.is_some() || self.movie.is_some() || self.bench.is_some()
    }

    fn environment(&self, t: f32, time: f32) -> Environment {
        Environment {
            hour: self.hour.at(t),
            season: self.season.at(t),
            wind: self.wind.at(t),
            cloudiness: self.clouds.at(t),
            fog: self.fog.at(t),
            tide: self.tide.map(|tide| tide.at(t)),
            time,
            ..Environment::default()
        }
    }

    fn camera(&self, world: &World) -> Camera {
        let mut camera = world.camera;
        if let Some(position) = self.position {
            camera.position = position;
        }
        // Backfaces are culled, so a camera inside a hill would see through it.
        camera.collide(&world.terrain);
        if let Some(target) = self.look {
            camera = Camera::looking_at(camera.position, target, 60.0);
            camera.fov = world.camera.fov;
        }
        if let Some(fov) = self.fov {
            camera.fov = fov.to_radians();
        }
        camera
    }

    /// Point the orbit turns around: `look`, or whatever stands at the origin
    /// of single-tree scenes, or a spot ahead of the camera.
    fn pivot(&self, world: &World, camera: &Camera) -> Vec3 {
        self.look.unwrap_or_else(|| {
            let (_, _, forward) = camera.basis();
            let distance = match &world.instances[..] {
                [only] => (Vec3::new(only.position[0], only.position[1], only.position[2]) - camera.position).length(),
                _ => 24.0,
            };
            camera.position + forward * distance
        })
    }

    fn orbit(&self, world: &World, t: f32) -> Camera {
        let camera = self.camera(world);
        let angle = self.orbit.at(t).to_radians();
        if angle == 0.0 {
            return camera;
        }
        let pivot = self.pivot(world, &camera);
        let arm = camera.position - pivot;
        let (sin, cos) = angle.sin_cos();
        let swung = Vec3::new(arm.x * cos - arm.z * sin, arm.y, arm.x * sin + arm.z * cos);
        let mut turned = Camera::looking_at(pivot + swung, pivot, 60.0);
        turned.fov = camera.fov;
        turned.collide(&world.terrain);
        turned
    }
}

pub async fn run(options: Options) -> Result<(), String> {
    let world = World::build(&options.scene, options.seed)?;
    if options.headless() {
        headless(&options, &world).await
    } else {
        let mut options = options;
        loop {
            match interactive(&mut options, &world).await {
                // Again, with less to do at a time.
                Err(Stop::Lost(reason)) if options.quality.lod_pixels < 5.0 => {
                    eprintln!("{reason}");
                    options.quality.lod_pixels *= 1.8;
                    options.quality.shadow_resolution = (options.quality.shadow_resolution / 2).max(512);
                    options.size = ((options.size.0 * 3 / 4).max(480), (options.size.1 * 3 / 4).max(270));
                    options.tuned = true;
                    eprintln!("Trying again with size={}x{} lod={:.1} shadow={}.",
                        options.size.0, options.size.1, options.quality.lod_pixels, options.quality.shadow_resolution);
                }
                Err(Stop::Lost(reason) | Stop::Error(reason)) => return Err(reason),
                Ok(()) => return Ok(()),
            }
        }
    }
}

/// Why the window closed on its own.
enum Stop {
    /// The driver reset the GPU; a new window may do better.
    Lost(String),
    Error(String),
}

impl From<String> for Stop {
    fn from(error: String) -> Self {
        Self::Error(error)
    }
}

impl From<&str> for Stop {
    fn from(error: &str) -> Self {
        Self::Error(error.to_owned())
    }
}

/// Lets go of a renderer whose device is lost. WGPU may wait for work that
/// will never finish and then panic, which must not end the program.
fn abandon(renderer: WorldRenderer) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(renderer)));
}

/// What to tell someone whose GPU was reset, with the stage that was running.
fn reset_report(renderer: &WorldRenderer) -> Option<String> {
    let reason = renderer.gpu.lost()?;
    let place = match renderer.timings.last() {
        Some((name, seconds)) => format!(" during '{name}', after {seconds:.2} s"),
        None => String::new(),
    };
    Some(format!("The graphics driver was reset{place}: {reason}"))
}

fn describe(gpu: &Gpu) -> String {
    let info = gpu.adapter.get_info();
    format!(
        "{} ({:?}), {} visibility atomics",
        info.name,
        info.device_type,
        if gpu.atomic64 { "64-bit" } else { "two-pass 32-bit" },
    )
}

async fn headless(options: &Options, world: &World) -> Result<(), String> {
    let gpu = Gpu::new(&Gpu::instance(), None, options.atomic64).await?;
    println!("ADAPTER: {}", describe(&gpu));
    let mut renderer = WorldRenderer::new(gpu, world, options.size.0, options.size.1, options.quality)?;
    renderer.split = options.split;
    renderer.stable = options.stable;
    renderer.debug = options.debug;
    if let Some(frames) = options.bench {
        return benchmark(options, world, &mut renderer, frames);
    }
    if let Some(span) = options.tour {
        return film_tour(options, world, &mut renderer, span);
    }
    if let Some(motion) = &options.study {
        return film_study(options, world, &mut renderer, motion);
    }
    let mut bystander = options.hero.then(|| Play::new(world));
    if let Some(play) = &mut bystander {
        play.player.sea = options.environment(0.0, 0.0).sea_level();
        for _ in 0..60 {
            play.update(1.0 / 60.0, &Controls::default(), world);
        }
    }
    let mut wildlife = world.wildlife.clone();
    let start = options.orbit(world, 0.0);
    for _ in 0..(options.wait * 60.0) as usize {
        let animals = bystander.as_mut().map_or(&mut wildlife, |play| &mut play.wildlife);
        animals.sense(&options.environment(0.0, 0.0), &start);
        animals.update(1.0 / 60.0, &world.terrain, &world.colliders, None);
    }
    let mut frame = |renderer: &mut WorldRenderer, t: f32, time: f32| {
        let camera = options.orbit(world, t);
        let environment = options.environment(t, time);
        let live = match &mut bystander {
            Some(play) => {
                play.wildlife.sense(&environment, &camera);
                play.wildlife.update(1.0 / 60.0, &world.terrain, &play.sunder.colliders, Some(&play.player));
                play.live(world, &camera, time, true)
            }
            None => {
                wildlife.sense(&environment, &camera);
                wildlife.update(1.0 / 60.0, &world.terrain, &world.colliders, None);
                let boat = world.boat.iter().flat_map(|boat| boat.instances(environment.sea_level()));
                Live { parts: wildlife.instances().chain(boat).collect(), ..scenery(world, &camera, time) }
            }
        };
        let encoder = renderer.render(&camera, &environment, &live, false);
        renderer.submit(encoder);
        renderer.wait();
    };
    // Enough frames for the temporal filter to gather its whole jitter pattern.
    let warm_up = if options.quality.temporal && options.debug == DebugView::None { options.settle } else { 2 };
    set_age(&renderer, world, options.age.0);
    for index in 0..warm_up {
        frame(&mut renderer, 0.0, options.time + (index as f32 - warm_up as f32) / 60.0);
    }
    if let Some(path) = &options.shot {
        save(path, &renderer)?;
        println!("SAVED {}", path.display());
    }
    if let Some(directory) = &options.movie {
        std::fs::create_dir_all(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
        for index in 0..options.frames {
            let t = index as f32 / (options.frames - 1) as f32;
            if options.age.0 != options.age.1 {
                set_age(&renderer, world, options.age.at(t));
            }
            // Two sub-steps per saved frame feed the temporal filter.
            frame(&mut renderer, t, options.time + (index as f32 - 0.5) / 30.0);
            frame(&mut renderer, t, options.time + index as f32 / 30.0);
            save(&directory.join(format!("{index:05}.png")), &renderer)?;
        }
        println!("SAVED {} frames to {}", options.frames, directory.display());
    }
    Ok(())
}

/// What a frame without the character needs.
fn scenery(world: &World, camera: &Camera, time: f32) -> Live {
    Live { lights: world.lights(camera, time, None, None), ..Live::default() }
}

/// What `study=row` presses this step.
fn rehearse(rehearsal: &mut Rehearsal, play: &mut Play, world: &World) -> Controls {
    let Some(boat) = play.boat else { return Controls::default() };
    let (controls, aim, act) = rehearsal.advance(1.0 / 60.0, &mut play.player, &boat, &world.terrain);
    if let Some(yaw) = aim {
        play.follow.yaw = yaw;
    }
    if act {
        play.use_boat(world);
    }
    controls
}

/// Films one movement from a camera that keeps pace, for judging animation.
fn film_study(options: &Options, world: &World, renderer: &mut WorldRenderer, motion: &str) -> Result<(), String> {
    let directory = options.movie.as_ref().ok_or("study needs movie=DIR")?;
    std::fs::create_dir_all(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    let mut play = Play::new(world);
    play.player.sea = options.environment(0.0, 0.0).sea_level();
    if let Some(at) = options.position {
        play.player.position = Vec3::new(at.x, world.terrain.height(at.x, at.z).max(play.player.sea - 1.2), at.z);
        if let Some(look) = options.look {
            play.face((look.x - at.x).atan2(at.z - look.z), world);
        }
    }
    let moving = |walk: bool, sprint: bool| Controls { forward: 1.0, stroll: walk, sprint, ..Controls::default() };
    const LEAD: u32 = 90;
    let mut rehearsal = Rehearsal::default();
    let row = motion == "row";
    if row {
        play.sea_state(&options.environment(0.0, 10.0));
        for _ in 0..(options.wait * 60.0) as usize {
            let controls = rehearse(&mut rehearsal, &mut play, world);
            play.update(1.0 / 60.0, &controls, world);
        }
    }
    for step in 0..LEAD + options.frames * 2 {
        let shown = step.checked_sub(LEAD);
        let mut controls = match motion {
            "walk" => moving(true, false),
            "run" => moving(false, false),
            "sprint" => moving(false, true),
            _ => Controls::default(),
        };
        if motion == "jump" {
            controls.stroll = shown.is_none();
            controls.jump = shown.is_some_and(|step| step < 4);
        }
        if motion == "slash" && shown.is_some_and(|step| step % 36 == 0) {
            play.slash(false);
        }
        if row {
            play.sea_state(&options.environment(0.0, 10.0 + options.wait + step as f32 / 60.0));
            controls = rehearse(&mut rehearsal, &mut play, world);
        }
        play.update(1.0 / 60.0, &controls, world);
        // Moods and poses take their time, so these skip ahead between
        // groups of pictures.
        let (group, pause) = match motion {
            "face" => (2, 28),
            "rest" => (4, 192),
            _ => (1, 0),
        };
        if shown.is_some_and(|step| step % group == 0) {
            for _ in 0..pause {
                play.update(1.0 / 60.0, &controls, world);
            }
        }
        if step + 16 < LEAD {
            continue;
        }
        let t = shown.unwrap_or(0) as f32 / (options.frames * 2) as f32;
        let angle = play.player.heading + options.orbit.at(t).to_radians();
        let (height, distance) = if motion == "face" { (1.5, 0.95) } else { (0.95, 3.4) };
        let mut middle = play.player.position + Vec3::new(0.0, height, 0.0);
        let mut away = Vec3::new(angle.sin(), 0.12 * height.recip(), -angle.cos()) * distance;
        let mut clock = 10.0 + step as f32 / 60.0;
        if let Some(boat) = play.boat.filter(|_| row) {
            // Round the boat: orbit=0 looks aft from ahead of it, 180 from astern.
            let angle = boat.heading + options.orbit.at(t).to_radians();
            middle = boat.position + Vec3::new(0.0, 0.65, 0.0);
            away = Vec3::new(angle.sin(), 0.42, -angle.cos()) * 5.0;
            clock += options.wait;
        }
        let camera = Camera::looking_at(middle + away, middle, options.fov.unwrap_or(42.0));
        let time = clock;
        play.wildlife.sense(&options.environment(t, time), &camera);
        renderer.apply(&play.edits());
        let encoder = renderer.render(&camera, &options.environment(t, time), &play.live(world, &camera, time, true), false);
        renderer.submit(encoder);
        renderer.wait();
        if let Some(step) = shown.filter(|step| step % 2 == 1) {
            save(&directory.join(format!("{:05}.png", step / 2)), renderer)?;
        }
    }
    println!("SAVED {} frames to {}", options.frames, directory.display());
    Ok(())
}

/// Plays the scripted tour, rendering every simulation step from shortly
/// before `span` so that temporal filtering and motion look as they do live.
fn film_tour(options: &Options, world: &World, renderer: &mut WorldRenderer, span: Sweep) -> Result<(), String> {
    let mut tour = Tour::new(world);
    tour.play.player.sea = options.environment(0.0, 0.0).sea_level();
    let mut advance = |renderer: Option<&mut WorldRenderer>| {
        let camera = tour.advance(world);
        let t = ((tour.clock() - span.0) / (span.1 - span.0).max(1.0e-6)).clamp(0.0, 1.0);
        if let Some(renderer) = renderer {
            let time = 10.0 + tour.clock();
            tour.play.wildlife.sense(&options.environment(t, time), &camera);
            renderer.apply(&tour.play.edits());
            let live = tour.play.live(world, &camera, time, true);
            let encoder = renderer.render(&camera, &options.environment(t, time), &live, false);
            renderer.submit(encoder);
            renderer.wait();
        }
        tour.clock()
    };
    let half = Tour::STEP * 0.5;
    let mut clock = 0.0;
    while clock + half < span.0 {
        let near = clock > span.0 - options.settle as f32 * Tour::STEP;
        clock = advance(near.then_some(&mut *renderer));
    }
    if clock == 0.0 {
        advance(Some(&mut *renderer));
    }
    if let Some(path) = &options.shot {
        save(path, renderer)?;
        println!("SAVED {}", path.display());
    }
    if let Some(directory) = &options.movie {
        std::fs::create_dir_all(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
        for index in 0..options.frames {
            let due = span.at(index as f32 / (options.frames - 1) as f32);
            while clock + half < due {
                // Widely spaced frames only need their own temporal history.
                let near = clock > due - options.settle as f32 * Tour::STEP;
                clock = advance(near.then_some(&mut *renderer));
            }
            save(&directory.join(format!("{index:05}.png")), renderer)?;
        }
        println!("SAVED {} frames to {}", options.frames, directory.display());
    }
    Ok(())
}

fn save(path: &Path, renderer: &WorldRenderer) -> Result<(), String> {
    let (width, height) = renderer.size();
    let pixels = renderer.read_image()?;
    let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    image::save_buffer(path, &rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn grow(world: &World, age: f32) -> Option<SurfelAsset> {
    let (skeleton, _) = world.growth.as_ref()?;
    Some(SurfelAsset::build("oak", skeleton.at_age(age.clamp(0.01, 1.0)).skin()))
}

fn set_age(renderer: &WorldRenderer, world: &World, age: f32) {
    if let (Some(asset), Some((_, slot))) = (grow(world, age), &world.growth) {
        renderer.update_asset(&world.assets[*slot], &asset);
    }
}

fn benchmark(options: &Options, world: &World, renderer: &mut WorldRenderer, frames: u32) -> Result<(), String> {
    set_age(renderer, world, options.age.0);
    let mut samples = Vec::new();
    let mut stages = Vec::new();
    let mut waits: Vec<(&str, Vec<f32>)> = Vec::new();
    renderer.careful = options.careful;
    let mut last = FrameStats::default();
    let warm_up = 3;
    for index in 0..frames + warm_up {
        let t = index.saturating_sub(warm_up) as f32 / (frames.max(2) - 1) as f32;
        let started = Instant::now();
        let (camera, time) = (options.orbit(world, t), index as f32 / 30.0);
        let live = scenery(world, &camera, time);
        let encoder = renderer.render(&camera, &options.environment(t, time), &live, false);
        renderer.submit(encoder);
        renderer.wait();
        if index >= warm_up {
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            last = renderer.stats();
            stages.extend(last.stage_ms);
            for &(name, seconds) in &renderer.timings {
                match waits.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, all)) => all.push(seconds),
                    None => waits.push((name, vec![seconds])),
                }
            }
        }
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "BENCH {} {}x{}: median {:.2} ms, p95 {:.2} ms over {frames} frames",
        world.name, options.size.0, options.size.1,
        samples[samples.len() / 2],
        samples[(samples.len() * 95 / 100).min(samples.len() - 1)],
    );
    println!(
        "  {} instances, {:.3} billion virtual surfels; drew {} + {} clusters (up to {} surfels), {} deferred, shadows {:?}{}",
        world.instances.len(),
        world.virtual_surfels() as f64 / 1.0e9,
        last.clusters[0], last.clusters[1], last.splats(), last.deferred, last.shadow_clusters,
        if last.overflowed() { "; QUEUE OVERFLOW" } else { "" },
    );
    // Means, because some shadow cascades are only drawn every few frames.
    for (index, name) in STAGES.iter().enumerate().take_while(|_| !stages.is_empty()) {
        let total: f32 = stages.iter().map(|stage| stage[index]).sum();
        println!("  {name:<14} {:>8.2} ms", total / stages.len() as f32);
    }
    for (name, all) in &mut waits {
        all.sort_by(f32::total_cmp);
        println!("  {name:<22} {:>8.2} ms, in {} of {frames} frames", all[all.len() / 2] * 1000.0, all.len());
    }
    Ok(())
}

/// Regrows a tree on a worker thread so the window never stalls.
struct Gardener {
    requests: flume::Sender<f32>,
    results: flume::Receiver<(SurfelAsset, Shape)>,
    busy: bool,
}

impl Gardener {
    fn hire(world: &World) -> Option<Self> {
        let (skeleton, _) = world.growth.clone()?;
        let (requests, inbox) = flume::bounded::<f32>(1);
        let (outbox, results) = flume::bounded(1);
        std::thread::spawn(move || {
            for age in inbox {
                let tree = skeleton.at_age(age.clamp(0.01, 1.0));
                let asset = SurfelAsset::build("oak", tree.skin());
                if outbox.send((asset, Shape::tree(&tree))).is_err() {
                    break;
                }
            }
        });
        Some(Self { requests, results, busy: false })
    }

    fn request(&mut self, age: f32) {
        self.busy = self.busy || self.requests.try_send(age).is_ok();
    }

    fn collect(&mut self) -> Option<(SurfelAsset, Shape)> {
        let made = self.results.try_recv().ok()?;
        self.busy = false;
        Some(made)
    }
}

struct Overlay {
    pixels: Vec<u8>,
}

impl Overlay {
    fn new() -> Self {
        Self { pixels: vec![0; (OVERLAY_SIZE[0] * OVERLAY_SIZE[1] * 4) as usize] }
    }

    fn text(&mut self, lines: &[String]) -> &[u8] {
        self.pixels.fill(0);
        let widest = lines.iter().map(|line| line.chars().count()).max().unwrap_or(0) as u32;
        let (width, height) = ((widest * 8 + 12).min(OVERLAY_SIZE[0]), (lines.len() as u32 * 14 + 10).min(OVERLAY_SIZE[1]));
        if lines.is_empty() {
            return &self.pixels;
        }
        for y in 0..height {
            for x in 0..width {
                self.put(x, y, [8, 12, 16, 150]);
            }
        }
        for (row, line) in lines.iter().enumerate() {
            for (column, character) in line.chars().enumerate() {
                for (y, bits) in glyph(character).into_iter().enumerate() {
                    for x in (0..3).filter(|x| bits & (1 << (2 - x)) != 0) {
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            self.put(
                                6 + column as u32 * 8 + x * 2 + dx,
                                6 + row as u32 * 14 + y as u32 * 2 + dy,
                                [236, 240, 228, 255],
                            );
                        }
                    }
                }
            }
        }
        &self.pixels
    }

    fn put(&mut self, x: u32, y: u32, color: [u8; 4]) {
        if x < OVERLAY_SIZE[0] && y < OVERLAY_SIZE[1] {
            let at = ((y * OVERLAY_SIZE[0] + x) * 4) as usize;
            self.pixels[at..at + 4].copy_from_slice(&color);
        }
    }
}

const HELP: [&str; 17] = [
    "",
    "CLICK: MOUSE LOOK   ESC: RELEASE, THEN QUIT",
    "WASD: RUN   SHIFT: SPRINT, KEEP GOING TO SURGE",
    "SPACE: JUMP, HOLD TO GLIDE   F: FLY (SPACE/C: UP/DOWN)",
    "STAND, HOLD CTRL, THEN SPACE: GIANT LEAP",
    "LEFT CLICK: CUT ANYTHING   RIGHT CLICK: THROW THE CUT",
    "Q: DASH   E: TAKE TEA (AT THE RED UMBRELLA)   WHEEL: ZOOM",
    "B: FREE CAMERA   R: START OVER, EVERYTHING MENDED",
    "[ ]: TIME OF DAY   , .: SEASON   - =: WIND",
    "; ': CLOUDS   T: TIME-LAPSE   P: PAUSE",
    "V: DEBUG VIEW   1 2: DETAIL",
    "O: OCCLUSION   L: SHADOWS   G: GRASS",
    "N: REPLAY GROWTH (SCENE=GROW)",
    "ARROWS: PICK A SETTING AND CHANGE IT   F3: KEEP THEM IN .ENV",
    "F2: SCREENSHOT",
    "TAB: THIS PANEL",
    "",
];

async fn interactive(options: &mut Options, world: &World) -> Result<(), Stop> {
    let sdl = sdl2::init()?;
    let mut window = sdl
        .video()?
        .window("Perfect Engine: Surfel World", options.size.0, options.size.1)
        .position_centered()
        .resizable()
        .vulkan()
        .build()
        .map_err(|error| error.to_string())?;
    let instance = Gpu::instance();
    // SAFETY: the surface is dropped before the window at the end of this scope.
    let surface = unsafe {
        let target = wgpu::SurfaceTargetUnsafe::from_window(&window).map_err(|error| error.to_string())?;
        instance.create_surface_unsafe(target).map_err(|error| error.to_string())?
    };
    let gpu = Gpu::new(&instance, Some(&surface), options.atomic64).await?;
    println!("ADAPTER: {}", describe(&gpu));
    let capabilities = surface.get_capabilities(&gpu.adapter);
    if !capabilities.usages.contains(wgpu::TextureUsages::COPY_DST) {
        return Err("This window system cannot receive buffer copies; use shot= or movie= instead.".into());
    }
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
    // The image is already sRGB-encoded and copied as raw bytes, so the plain
    // and sRGB variants of a format behave identically.
    let format = [Bgra8Unorm, Rgba8Unorm, Bgra8UnormSrgb, Rgba8UnormSrgb]
        .into_iter()
        .find(|format| capabilities.formats.contains(format))
        .ok_or("The window offers no 8-bit colour format.")?;
    let bgra = matches!(format, Bgra8Unorm | Bgra8UnormSrgb);
    let older = !gpu.atomic64;
    if older && !options.tuned {
        (options.size, options.preset, options.quality) = ((960, 540), "minimum", Quality::minimum());
        options.target = 60;
        window.set_size(options.size.0, options.size.1).map_err(|error| error.to_string())?;
        println!("An older GPU: starting with preset=minimum target=60 size=960x540. Set preset= or size= to choose for yourself.");
    }
    let size = options.size;
    let mut configuration = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::COPY_DST,
        format,
        width: size.0,
        height: size.1,
        present_mode: if options.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync },
        desired_maximum_frame_latency: 2,
        alpha_mode: capabilities.alpha_modes[0],
        view_formats: vec![],
    };
    let mut renderer = WorldRenderer::new(gpu, world, size.0, size.1, options.quality)?;
    renderer.debug = options.debug;
    renderer.split = options.split;
    // A screen that is waited for can't show more than it does.
    let shown = sdl.video()?.current_display_mode(window.display_index()?).map_or(60, |mode| mode.refresh_rate.max(24) as u32);
    let most = if options.vsync { shown } else { u32::MAX };
    let reachable = |target: u32| target.min(most);
    let mut pace = Pace::new(reachable(options.target));
    // How much smaller older GPUs draw because the window has grown.
    let mut fit = 1.0;
    let mut knob = 0;
    // The first frames, and those after a new size, draw everything at once,
    // so they are watched.
    let mut watched = 3;
    // Work for a slow GPU must not pile up, or the system resets it. It gets
    // one stage at a time until its frames are short enough to queue.
    let mut slow = false;
    surface.configure(&renderer.gpu.device, &configuration);

    let mut events = sdl.event_pump()?;
    let mouse = sdl.mouse();
    let mut free = options.orbit(world, 0.0);
    let mut environment = options.environment(0.0, 0.0);
    let mut velocity = Vec3::ZERO;
    // Asking for a particular view starts with the free camera there.
    let mut following = options.position.is_none() && options.look.is_none();
    let (mut paused, mut lapse, mut captured, mut help) = (false, false, false, true);
    let mut play = Play::new(world);
    let mut camera = free;
    let mut gardener = Gardener::hire(world);
    let mut age = if gardener.is_some() { 0.02 } else { 1.0 };
    let mut full_grown = false;
    let mut overlay = Overlay::new();
    let mut previous = Instant::now();
    let mut overlay_due = Duration::ZERO;
    let mut smoothed = 1.0 / 60.0;
    let mut screenshots = 0;

    'running: loop {
        let now = Instant::now();
        let elapsed = now - previous;
        previous = now;
        let step = elapsed.as_secs_f32().min(0.1);
        smoothed += (elapsed.as_secs_f32() - smoothed) * 0.08;

        let mut resized = false;
        let mut capture = false;
        let mut dash = false;
        let mut retuned = false;
        for event in events.poll_iter() {
            match event {
                Event::Quit { .. } => break 'running,
                Event::Window { win_event: WindowEvent::SizeChanged(..), .. } => resized = true,
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, .. } if !captured => {
                    captured = true;
                    mouse.set_relative_mouse_mode(true);
                }
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, .. } if following => play.slash(false),
                Event::MouseButtonDown { mouse_btn: MouseButton::Right, .. } if following => play.slash(true),
                Event::MouseMotion { xrel, yrel, .. } if captured => {
                    let sensitivity = free.fov * 0.0022;
                    let (yaw, pitch) = (xrel as f32 * sensitivity, -yrel as f32 * sensitivity);
                    if following {
                        play.follow.turn(yaw, pitch);
                    } else {
                        free.turn(yaw, pitch);
                    }
                }
                Event::MouseWheel { y, .. } if following => {
                    play.follow.zoom = (play.follow.zoom * 0.86f32.powi(y)).clamp(0.7, 14.0);
                }
                Event::KeyDown { keycode: Some(key), repeat: false, .. } => {
                    let mut quality = options.quality;
                    let mut turn = None;
                    match key {
                        Keycode::Escape if captured => {
                            captured = false;
                            mouse.set_relative_mouse_mode(false);
                        }
                        Keycode::Escape => break 'running,
                        Keycode::Tab => help = !help,
                        Keycode::F if following => play.player.toggle_flight(),
                        Keycode::E if following => {
                            if !play.use_boat(world) {
                                play.take_tea(world);
                            }
                        }
                        Keycode::Q if following => dash = true,
                        Keycode::B => {
                            following = !following;
                            free = Camera { fov: free.fov, ..camera };
                            velocity = Vec3::ZERO;
                        }
                        Keycode::P => paused = !paused,
                        Keycode::T => lapse = !lapse,
                        Keycode::R => {
                            free = options.orbit(world, 0.0);
                            play.restart(world);
                            renderer.cut();
                        }
                        Keycode::V => renderer.debug = renderer.debug.next(),
                        Keycode::O => quality.occlusion_culling = !quality.occlusion_culling,
                        Keycode::L => quality.shadows = !quality.shadows,
                        Keycode::G => quality.grass = !quality.grass,
                        Keycode::NUM_1 => quality.lod_pixels = (quality.lod_pixels * 1.25).min(16.0),
                        Keycode::NUM_2 => quality.lod_pixels = (quality.lod_pixels / 1.25).max(0.4),
                        Keycode::N => (age, full_grown) = (0.02, false),
                        Keycode::Up => knob = (knob + KNOBS.len() - 1) % KNOBS.len(),
                        Keycode::Down => knob = (knob + 1) % KNOBS.len(),
                        Keycode::Left => turn = Some(false),
                        Keycode::Right => turn = Some(true),
                        Keycode::F2 => capture = true,
                        Keycode::F3 => match options.choice().save() {
                            Ok(()) => println!("Kept these settings in .env."),
                            Err(error) => eprintln!("Can't keep the settings: {error}"),
                        },
                        _ => {}
                    }
                    if quality != options.quality {
                        (options.quality, retuned) = (quality, true);
                    }
                    if let Some(value) = turn.and_then(|up| options.choice().next(&KNOBS[knob], up)) {
                        options.set(KNOBS[knob].name, value)?;
                        retuned = true;
                    }
                }
                _ => {}
            }
        }
        if retuned {
            // What was found for other settings does not hold for these.
            options.tuned = true;
            pace = Pace::new(reachable(options.target));
        }
        if retuned || pace.note(elapsed.as_secs_f32()) {
            renderer.set_quality(fitted(&pace, options.quality, fit))?;
            let ((width, height), lod) = (renderer.drawn_size(), renderer.quality.lod_pixels);
            println!("{}, drawing {width}x{height} with surfels of {lod:.1} pixels.", match (options.target, pace.steps()) {
                (0, _) | (_, 0) => "Detail as chosen".to_owned(),
                (target, steps) => format!("For {target} frames per second, detail is {steps} of {} steps lower", Pace::STEPS),
            });
        }

        let keys = events.keyboard_state();
        let axis = |positive, negative| {
            keys.is_scancode_pressed(positive) as i32 as f32 - keys.is_scancode_pressed(negative) as i32 as f32
        };
        let fast = sdl.keyboard().mod_state().intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
        let (right, up, forward) = (
            axis(Scancode::D, Scancode::A), axis(Scancode::Space, Scancode::C), axis(Scancode::W, Scancode::S),
        );
        let controls = if following {
            Controls {
                right,
                forward,
                climb: up,
                jump: keys.is_scancode_pressed(Scancode::Space),
                sprint: fast,
                stroll: keys.is_scancode_pressed(Scancode::LCtrl),
            }
        } else {
            let wish = Vec3::new(right, up, forward) * if fast { 60.0 } else { 9.0 };
            velocity = velocity + (wish - velocity) * (1.0 - (-step * 9.0).exp());
            free.travel(velocity * step);
            free.collide(&world.terrain);
            Controls::default()
        };
        if dash {
            play.dash(&controls);
        }
        play.sea_state(&environment);
        play.wildlife.sense(&environment, &camera);
        let view = play.update(step, &controls, world);
        camera = if following { view } else { free };
        renderer.apply(&play.edits());

        environment.hour = (environment.hour
            + axis(Scancode::RightBracket, Scancode::LeftBracket) * step * 1.5
            + if lapse { step * 0.6 } else { 0.0 }).rem_euclid(24.0);
        environment.season = (environment.season
            + axis(Scancode::Period, Scancode::Comma) * step * 0.35
            + if lapse { step * 0.05 } else { 0.0 }).rem_euclid(4.0);
        environment.wind = (environment.wind + axis(Scancode::Equals, Scancode::Minus) * step * 0.6).clamp(0.0, 2.0);
        environment.cloudiness =
            (environment.cloudiness + axis(Scancode::Apostrophe, Scancode::Semicolon) * step * 0.4).clamp(0.0, 1.0);
        if !paused {
            environment.time += step;
        }

        if let (Some(gardener), Some((_, slot))) = (&mut gardener, &world.growth) {
            if let Some((asset, shape)) = gardener.collect() {
                renderer.update_asset(&world.assets[*slot], &asset);
                play.sunder.colliders.set_shape(world.assets[*slot].root, shape);
            }
            if !full_grown && !gardener.busy {
                gardener.request(age);
                full_grown = age >= 1.0;
                age = (age + step * 0.09).min(1.0);
            }
        }

        if resized {
            let (width, height) = window.vulkan_drawable_size();
            if width >= 16 && height >= 16 {
                if older {
                    // A bigger window shows the same number of pixels, larger.
                    let (from, to) = (options.size.0 * options.size.1, width * height);
                    fit = (from as f32 / to as f32).sqrt().min(1.0);
                    renderer.set_quality(fitted(&pace, options.quality, fit))?;
                }
                renderer.resize(width, height)?;
                (configuration.width, configuration.height) = (width, height);
                watched = 3;
                surface.configure(&renderer.gpu.device, &configuration);
            }
        }
        overlay_due = overlay_due.saturating_sub(elapsed);
        if overlay_due.is_zero() {
            overlay_due = Duration::from_millis(250);
            let lines = if help {
                let mut lines = status(&renderer, world, &environment, smoothed, following.then_some(&play));
                lines.splice(1..1, tuning(options, &pace, knob));
                lines
            } else {
                Vec::new()
            };
            renderer.set_overlay(overlay.text(&lines));
        }

        let frame = match surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                surface.configure(&renderer.gpu.device, &configuration);
                continue;
            }
            Err(wgpu::SurfaceError::Timeout) => continue,
            Err(error) => {
                let Some(report) = reset_report(&renderer) else {
                    return Err(Stop::Error(format!("The window surface failed: {error}")));
                };
                abandon(renderer);
                return Err(Stop::Lost(report));
            }
        };
        let visible = !(following && play.follow.first_person());
        let live = play.live(world, &camera, environment.time, visible);
        renderer.careful = watched > 0 || slow;
        let mut encoder = renderer.render(&camera, &environment, &live, bgra);
        if renderer.careful {
            if let Some(report) = reset_report(&renderer) {
                drop(encoder);
                abandon(renderer);
                return Err(Stop::Lost(report));
            }
            let total: f32 = renderer.timings.iter().map(|(_, seconds)| seconds).sum();
            slow = total > if slow { 0.12 } else { 0.2 };
            if watched > 0 {
                let stages: Vec<String> = renderer.timings.iter().filter(|(_, seconds)| *seconds > 0.02)
                    .map(|(name, seconds)| format!("{name} {:.0} ms", seconds * 1000.0)).collect();
                println!("WATCHED FRAME: {:.0} ms ({})", total * 1000.0, stages.join(", "));
                watched -= 1;
                if watched == 0 && slow && !options.tuned {
                    options.tuned = true;
                    (options.size, options.preset, options.quality) = ((640, 360), "minimum", Quality::minimum());
                    renderer.set_quality(fitted(&pace, options.quality, fit))?;
                    window.set_size(options.size.0, options.size.1).map_err(|error| error.to_string())?;
                    println!("Too slow to play: going down to preset=minimum size=640x360.");
                }
            }
        } else {
            slow = elapsed.as_secs_f32() > 0.2;
        }
        renderer.copy_to_texture(&mut encoder, &frame.texture);
        renderer.submit(encoder);
        frame.present();
        if capture {
            screenshots += 1;
            let path = PathBuf::from(format!("surfel-world-{screenshots:03}.png"));
            let encoder = renderer.render(&camera, &environment, &live, false);
            renderer.submit(encoder);
            save(&path, &renderer)?;
            println!("SAVED {}", path.display());
        }
    }
    renderer.wait();
    drop(surface);
    drop(window);
    Ok(())
}

fn fitted(pace: &Pace, quality: Quality, fit: f32) -> Quality {
    let quality = pace.apply(quality);
    Quality { scale: (quality.scale * fit).max(0.1), ..quality }
}

/// What the target frame rate has cost, and the setting the arrow keys turn.
fn tuning(options: &Options, pace: &Pace, knob: usize) -> Vec<String> {
    let mut lines = Vec::new();
    if options.target > 0 {
        lines.push(match (pace.steps(), pace.struggling) {
            (_, true) => format!("TARGET {} FPS IS OUT OF REACH: LOWER THE DETAIL", options.target),
            (0, _) => format!("TARGET {} FPS: DETAIL AS CHOSEN", options.target),
            (steps, _) => format!("TARGET {} FPS: DETAIL LOWERED BY {steps} OF {} STEPS", options.target, Pace::STEPS),
        });
    }
    let knob = &KNOBS[knob];
    let value = match (knob.name, options.choice().value(knob.name)) {
        ("target", value) if value == "0" => "NONE".to_owned(),
        (_, value) => value.to_uppercase(),
    };
    lines.push(format!("< {}: {value} >", knob.label));
    lines
}

fn status(renderer: &WorldRenderer, world: &World, environment: &Environment, seconds: f32, play: Option<&Play>) -> Vec<String> {
    let stats = renderer.stats();
    let (width, height) = renderer.size();
    let season = ["SUMMER", "AUTUMN", "WINTER", "SPRING"][(environment.season + 0.5).rem_euclid(4.0) as usize % 4];
    let mut lines = vec![
        format!("{:.1} FPS  {:.1} MS  {width}X{height}{}", 1.0 / seconds.max(1.0e-4), seconds * 1000.0, match renderer.drawn_size() {
            drawn if drawn == (width, height) => String::new(),
            (width, height) => format!(" FROM {width}X{height}"),
        }),
        match world.virtual_surfels() as f64 {
            count if count < 1.0e9 => format!("{:.2} MILLION VIRTUAL SURFELS", count / 1.0e6),
            count => format!("{:.2} BILLION VIRTUAL SURFELS", count / 1.0e9),
        },
        format!("{:.2} M SPLATTED  {} + {} CLUSTERS", stats.splats() as f64 / 1.0e6, stats.clusters[0], stats.clusters[1]),
    ];
    if let Some(stages) = stats.stage_ms {
        lines.push(format!("GPU {:.1} MS: SHADOW {:.1} SPLAT {:.1} LIGHT {:.1}",
            stages.iter().sum::<f32>(), stages[1], stages[2] + stages[4], stages[6]));
    }
    if stats.overflowed() {
        lines.push("CLUSTER QUEUE FULL: PRESS 1 TO LOWER DETAIL".to_owned());
    }
    lines.push(format!(
        "{:02}:{:02}  {season}  WIND {:.1}  CLOUDS {:.1}  {}",
        environment.hour as u32, (environment.hour.fract() * 60.0) as u32,
        environment.wind, environment.cloudiness, match play.map(|play| play.player.gait) {
            _ if play.is_some_and(Play::drinking) => "TAKING TEA",
            None => "FREE CAMERA",
            Some(Gait::Ground) => "ON FOOT",
            Some(Gait::Air) => "FALLING",
            Some(Gait::Glide) => "GLIDING",
            Some(Gait::Swim) => "SWIMMING",
            Some(Gait::Fly) => "FLYING",
        },
    ));
    if let Some(play) = play {
        if play.aboard() {
            lines.push("IN THE BOAT: WASD ROWS, E GETS OUT".to_owned());
        } else if play.boat.is_some_and(|boat| boat.within_reach(&play.player)) {
            lines.push("PRESS E TO GET IN THE BOAT".to_owned());
        }
        if play.near_tea(world) && !play.drinking() {
            lines.push("PRESS E FOR TEA".to_owned());
        } else if play.warmth > 0.0 {
            lines.push(format!("WARMED BY TEA: {:.0} S", play.warmth));
        }
    }
    lines.extend(HELP.iter().map(|line| line.to_string()));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Option<Options>, String> {
        Options::parse(text.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_accept_constants_and_sweeps() {
        let options = parse("scene=stress:5000 hour=5..21 season=1 size=640x360 occlusion=off frames=10 movie=x")
            .unwrap()
            .unwrap();
        assert_eq!(options.scene, Scene::Stress(5000));
        assert_eq!(options.hour, Sweep(5.0, 21.0));
        assert_eq!(options.hour.at(0.5), 13.0);
        assert_eq!(options.season, Sweep(1.0, 1.0));
        assert_eq!(options.size, (640, 360));
        assert!(!options.quality.occlusion_culling && options.headless());
    }

    #[test]
    fn bad_options_are_rejected_with_the_key_name() {
        for text in ["hour=noon", "size=640", "size=0x9", "lod=0", "occlusion=maybe", "warp=9", "tide=4", "time=0", "at=1,2", "scene=moon"] {
            let key = text.split('=').next().unwrap();
            assert!(parse(text).unwrap_err().starts_with(key), "{text}");
        }
        assert!(parse("island").is_err());
        assert!(parse("movie=x").is_err());
        assert_eq!(parse("help"), Ok(None));
    }

    #[test]
    fn overlay_text_stays_inside_its_texture() {
        let mut overlay = Overlay::new();
        let lines = vec!["W".repeat(200); 60];
        assert_eq!(overlay.text(&lines).len(), (OVERLAY_SIZE[0] * OVERLAY_SIZE[1] * 4) as usize);
        assert!(overlay.text(&[]).iter().all(|&byte| byte == 0));
    }
}
