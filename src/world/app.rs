//! Front end of the surfel world: an interactive window, plus headless
//! screenshots, frame sequences and benchmarks.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod, Scancode};
use sdl2::mouse::{MouseButton, MouseUtil};

use crate::geometry::implicit::Vec3;
use super::asset::SurfelAsset;
use super::boat::Rehearsal;
use super::camera::Camera;
use super::collide::Shape;
use super::console::{self, Console, Edit, Errand, Stage};
use super::controls::{key_name, Action, Group, Input, Mousing, Pilot, Press};
use super::gpu::Gpu;
use super::menu::{self, Menu, Meter, Order, Page, Settings};
use super::overlay::{Ink, Placement, Sheet, ADVANCE, ALERT, KEY, LINE, PAPER, PLAIN, QUIET, TITLE};
use super::places;
use super::play::{Play, Tour};
use super::player::{Controls, Gait};
use super::renderer::{DebugView, Environment, FrameStats, Live, Quality, WorldRenderer, STAGES};
use super::sand::Surf;
use super::sandbox::Script;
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
  day=0..12 (phase of the moon: 0 full, 3 half, 7 new, 10 half)
  wind=0.45  clouds=0.55  fog=0.0022  tide=0.3 (metres; follows the hour)  age=1 (scene=grow)
Camera
  at=x,y,z  look=x,y,z  fov=62  orbit=a..b (degrees around the look point)
Character
  hero=on|off       show the character in headless images (always there in the window)
  study=walk|run|sprint|jump|slash|face|rest|row|dig|castle|tunnel  (at= and look=
                    say where; row: push the boat out, climb in and row;
                    wait= skips ahead;
                    capsize: four stills of a beam sea rolling her over;
                    sink: six stills of her cutting it in two, and after)
                      film her moving, up close: with frames=N movie=DIR;
                    view it from orbit=degrees
  study=pierce      film her flying up through a cloud, and the hole she leaves
                    (tour=a..b picks a part of it)
  tour=a..b         film the scripted tour between two moments (seconds):
                    tea, sword practice, a giant leap, a surge
                    and a flight
Playing
  mouse=1.0         speed of the mouse; invert=on swaps up and down
  console='time 18:30; weather storm; go beach'
                    what one could type in the game's console (the ` key; help
                    lists the commands). Works for pictures too
Output
  size=1280x720
  shot=out.png      render headlessly and save one image
  frames=N movie=DIR   save N numbered images
  wait=SECONDS      let the animals live this long before the first image
  bench=N           time N headless frames
  overlay=menu|controls|graphics|console|status|keys   show text over a picture
Quality and debugging
  preset=minimum|low|medium|high|ultra
                    the lower, the faster; put it before other quality options.
                    detail= is the same
  target=60         frames per second to keep: draws a smaller picture with
                    larger surfels while there is no time for more, and says
                    so in the corner. 0 never does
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
    day: Sweep,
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
    console: Option<String>,
    overlay: Option<Cover>,
    mousing: Mousing,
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
            day: fixed(environment.day),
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
            console: None,
            overlay: None,
            mousing: Mousing::default(),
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
            if options.shot.is_some() || options.bench.is_some() || (options.tour.is_some() && options.study.as_deref() != Some("pierce")) {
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
        self.tuned |= ["size", "preset", "detail", "lod", "scale", "shadow", "shadows"].contains(&key);
        match key {
            "scene" => self.scene = Scene::parse(value)?,
            "seed" => self.seed = integer(value, 0, u32::MAX as u64)?,
            "size" => {
                let (width, height) = value.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
                self.size = (integer(width, 16, 16_384)?, integer(height, 16, 16_384)?);
            }
            "hour" => self.hour = Sweep::parse(value)?,
            "season" => self.season = Sweep::parse(value)?,
            "day" => self.day = Sweep::parse(value)?,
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
                "walk" | "run" | "sprint" | "jump" | "slash" | "face" | "rest" | "row" | "capsize" | "sink" | "pierce" | "dig" | "castle" | "tunnel" => (self.study, self.hero) = (Some(value.to_owned()), true),
                _ => return Err(format!("unknown movement '{value}'")),
            },
            "tour" => {
                let sweep = Sweep::parse(value)?;
                if sweep.0 < 0.0 || sweep.1 < sweep.0 || sweep.1 > 600.0 {
                    return Err("expected seconds within 0..600".to_owned());
                }
                self.tour = Some(sweep);
            }
            "console" => self.console = Some(value.to_owned()),
            "overlay" => {
                self.overlay = Some(match value {
                    "menu" => Cover::Menu(Page::Main),
                    "controls" => Cover::Menu(Page::Controls),
                    "graphics" => Cover::Menu(Page::Graphics),
                    "console" => Cover::Console,
                    "status" => Cover::Status(Panel::Brief),
                    "keys" => Cover::Status(Panel::Full),
                    _ => return Err(format!("unknown overlay '{value}'")),
                });
            }
            "mouse" => self.mousing.speed = positive(value, 0.2, 4.0)?,
            "invert" => self.mousing.inverted = switch(value)?,
            "temporal" => self.quality.temporal = switch(value)?,
            "atomic64" => self.atomic64 = switch(value)?,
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
            _ => {
                let mut choice = self.choice();
                if !choice.set(key, value)? {
                    return Err("unknown option; run with 'help' for the list".to_owned());
                }
                (self.preset, self.quality, self.target) = (choice.preset, choice.quality, choice.target);
            }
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
            day: self.day.at(t),
            wind: self.wind.at(t),
            cloudiness: self.clouds.at(t),
            fog: self.fog.at(t),
            tide: self.tide.map(|tide| tide.at(t)),
            time,
            ..Environment::default()
        }
    }

    /// Runs console commands before anything is drawn, and takes over what
    /// they changed.
    fn obey(&mut self, text: &str, world: &World, play: &mut Play, console: &mut Console) {
        let before = self.environment(0.0, 0.0);
        let mut environment = before;
        play.player.sea = before.sea_level();
        play.wildlife.sense(&before, &self.camera(world));
        play.update(1.0 / 60.0, &Controls::default(), world);
        let started = play.player.position;
        let (mut pace, mut choice) = (1.0, self.choice());
        let mut stage = Stage {
            world, play, places: &places::all(world), environment: &mut environment, original: &before,
            choice: &mut choice, pace: &mut pace, errands: Vec::new(),
        };
        console.write(text);
        console.take();
        let answers = stage.enter(text);
        let errands = stage.errands;
        (self.preset, self.quality, self.target) = (choice.preset, choice.quality, choice.target);
        console.answer(&answers);
        for (line, _) in &answers {
            println!("{line}");
        }
        for (sweep, was, now) in [
            (&mut self.hour, before.hour, environment.hour),
            (&mut self.season, before.season, environment.season),
            (&mut self.wind, before.wind, environment.wind),
            (&mut self.clouds, before.cloudiness, environment.cloudiness),
            (&mut self.fog, before.fog, environment.fog),
        ] {
            if was != now {
                *sweep = Sweep(now, now);
            }
        }
        if before.tide != environment.tide {
            self.tide = environment.tide.map(|tide| Sweep(tide, tide));
        }
        let framed = self.position.is_some() || self.look.is_some();
        if !framed && (errands.contains(&Errand::Moved) || play.player.position != started || text.contains("spawn")) {
            // Look over her shoulder, wherever she is now.
            play.player.sea = environment.sea_level();
            let view = (0..90).map(|_| play.update(1.0 / 60.0, &Controls::default(), world)).last();
            if let Some(view) = view {
                self.position = Some(view.position);
                self.look = Some(view.position + view.basis().2 * 5.0);
            }
        }
        for errand in errands {
            if let Errand::Shot(name) = errand {
                self.shot = self.shot.take().or(Some(picture(name.as_deref().unwrap_or("surfel-world"))));
            }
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
    let mut front = Front::new(options);
    let mut bystander = (options.hero || options.console.is_some()).then(|| Play::new(world));
    let mut options = options.clone();
    if let (Some(text), Some(play)) = (options.console.clone(), &mut bystander) {
        options.obey(&text, world, play, &mut front.console);
    }
    let options = &options;
    let gpu = Gpu::new(&Gpu::instance(), None, options.atomic64).await?;
    println!("ADAPTER: {}", describe(&gpu));
    let mut renderer = WorldRenderer::new(gpu, world, options.size.0, options.size.1, options.quality)?;
    renderer.split = options.split;
    renderer.stable = options.stable;
    renderer.debug = options.debug;
    if let Some(frames) = options.bench {
        return benchmark(options, world, &mut renderer, frames);
    }
    if options.study.as_deref() == Some("pierce") {
        let (tour, length) = Tour::pierce(world, &options.environment(0.0, 10.0)).ok_or("there is no cloud to fly through; try clouds=0.5")?;
        return film_tour(options, world, &mut renderer, tour, options.tour.unwrap_or(Sweep(0.0, length)));
    }
    if let Some(span) = options.tour {
        return film_tour(options, world, &mut renderer, Tour::new(world), span);
    }
    if let Some(motion) = &options.study {
        return film_study(options, world, &mut renderer, motion);
    }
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
        let started = Instant::now();
        if index + 1 == warm_up && options.overlay.is_some() {
            // The figures are those of the frame before.
            front.paint(&mut renderer, world, &options.environment(0.0, 0.0), &options.choice(), None, None);
        }
        frame(&mut renderer, 0.0, options.time + (index as f32 - warm_up as f32) / 60.0);
        front.frame = started.elapsed().as_secs_f32();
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
    if motion == "capsize" {
        return film_capsize(options, world, renderer, &mut play, directory);
    }
    if motion == "sink" {
        return film_sink(options, world, renderer, &mut play, directory);
    }
    play.tools.surf = Surf::of(&options.environment(0.0, 10.0));
    let mut script = Script::of(motion, &mut play, world, options.position.is_some());
    // Work in the sand is watched from one place, from over her shoulder.
    let works = !script.is_over();
    let site = (play.player.position, play.player.heading);
    let mut trail: Vec<Vec3> = Vec::new();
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
        play.tools.surf = Surf::of(&options.environment(0.0, 10.0 + step as f32 / 60.0));
        if row {
            play.sea_state(&options.environment(0.0, 10.0 + options.wait + step as f32 / 60.0));
            controls = rehearse(&mut rehearsal, &mut play, world);
        } else if shown.is_some() && !script.is_over() {
            controls = script.advance(1.0 / 60.0, &mut play, world);
        }
        play.update(1.0 / 60.0, &controls, world);
        // Moods and poses take their time, so these skip ahead between
        // groups of pictures.
        let (group, pause) = match motion {
            "face" => (2, 28),
            "rest" => (4, 192),
            "dig" => (2, 70),
            "castle" => (2, 130),
            "tunnel" => (2, 120),
            _ => (1, 0),
        };
        if shown.is_some_and(|step| step % group == 0) {
            for _ in 0..pause {
                if !script.is_over() {
                    controls = script.advance(1.0 / 60.0, &mut play, world);
                }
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
        let mut camera = Camera::looking_at(middle + away, middle, options.fov.unwrap_or(42.0));
        if works {
            let angle = site.1 + options.orbit.at(t).to_radians();
            let middle = site.0 + Vec3::new(site.1.sin() * 0.8, 0.35, -site.1.cos() * 0.8);
            camera = Camera::looking_at(middle + Vec3::new(angle.sin(), 0.6, -angle.cos()) * 2.7, middle, options.fov.unwrap_or(42.0));
            if motion == "tunnel" {
                // Behind her on the way in; from the far end once she leaves.
                let forward = Vec3::new(site.1.sin(), 0.0, -site.1.cos());
                let along = |at: &Vec3| (*at - site.0).dot(forward);
                let gone = along(&play.player.position);
                if trail.last().is_none_or(|last| gone > along(last)) {
                    trail.push(play.player.position);
                }
                let last = trail.last().copied().unwrap_or(site.0);
                let head = Vec3::new(0.0, 0.85, 0.0);
                camera = if gone > along(&last) - 0.3 {
                    let behind = trail.iter().rev().find(|at| along(at) < gone - 1.9).copied().unwrap_or(site.0 + forward * (gone - 1.9));
                    Camera::looking_at(behind + head, play.player.position + head + forward, options.fov.unwrap_or(70.0))
                } else {
                    Camera::looking_at(last + head + forward * 0.25, site.0 + head * 1.4, options.fov.unwrap_or(75.0))
                };
            }
        }
        let time = clock;
        play.wildlife.sense(&options.environment(t, time), &camera);
        play.part_clouds(&options.environment(t, time), world);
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

/// Draws the boat from just above the water, `orbit` degrees round from her
/// bow, after letting the picture settle, and saves it as `name`.
fn shoot(
    options: &Options, world: &World, renderer: &mut WorldRenderer, play: &mut Play,
    (middle, distance, height, orbit): (Vec3, f32, f32, f32), path: &std::path::Path,
) -> Result<(), String> {
    let Some(boat) = play.boat else { return Err("no boat".into()) };
    let angle = boat.heading + orbit.to_radians();
    let eye = middle + Vec3::new(angle.sin() * distance, height, -angle.cos() * distance);
    let camera = Camera::looking_at(eye, middle, options.fov.unwrap_or(42.0));
    let time = boat.weather[3];
    let wind_heading = boat.weather[1].atan2(boat.weather[0]);
    let environment = Environment { wind_heading, ..options.environment(0.0, time) };
    play.wildlife.sense(&environment, &camera);
    renderer.apply(&play.edits());
    let live = play.live(world, &camera, time, true);
    for _ in 0..6 {
        let encoder = renderer.render(&camera, &environment, &live, false);
        renderer.submit(encoder);
        renderer.wait();
    }
    save(path, renderer)?;
    println!("SAVED {}", path.display());
    Ok(())
}

/// `study=capsize`: she sits beam on to the breakers until it goes over.
fn film_capsize(
    options: &Options, world: &World, renderer: &mut WorldRenderer, play: &mut Play, directory: &std::path::Path,
) -> Result<(), String> {
    let started = options.environment(0.0, 10.0 + options.wait);
    play.sea_state(&started);
    play.float_boat(world, 2.2);
    // The wind, and with it the sea, straight at this beach.
    let Some(boat) = play.boat else { return Err("no boat".into()) };
    let (_, gx, gz) = world.terrain.sample(boat.position.x, boat.position.z);
    play.sea_state(&Environment { wind_heading: gz.atan2(gx), ..started });
    if let Some(boat) = &mut play.boat {
        boat.man();
    }
    let mut taken = 0;
    let mut since = 0.0;
    for step in 0..60 * 120 {
        play.update(1.0 / 60.0, &Controls::default(), world);
        let Some(boat) = play.boat else { break };
        let heel = boat.heel().abs();
        since += if boat.over { 1.0 / 60.0 } else { 0.0 };
        // Settled, heeling hard, on the way over, and bottom up with her out.
        let due = match taken {
            0 => step > 40 && heel > 0.3,
            1 => heel > 0.75,
            2 => heel > 1.7,
            _ => since > 3.5,
        };
        if due {
            println!("t={:.2} heel={heel:.2} bilge={:.2}", step as f32 / 60.0, boat.bilge);
            let middle = boat.position + Vec3::new(0.0, 0.5, 0.0);
            let view = (middle, if taken == 3 { 6.5 } else { 5.0 }, if taken == 3 { 2.2 } else { 1.1 }, options.orbit.at(0.0));
            shoot(options, world, renderer, play, view, &directory.join(format!("{taken}.png")))?;
            taken += 1;
            if taken == 4 {
                return Ok(());
            }
        }
    }
    Err("it stayed the right way up".into())
}

/// `study=sink`: afloat in the shallows, the blow, and the halves going down.
fn film_sink(
    options: &Options, world: &World, renderer: &mut WorldRenderer, play: &mut Play, directory: &std::path::Path,
) -> Result<(), String> {
    const STEP: f32 = 1.0 / 60.0;
    play.sea_state(&options.environment(0.0, 10.0 + options.wait));
    play.float_boat(world, 2.3);
    let run = |play: &mut Play, seconds: f32| {
        for _ in 0..(seconds / STEP) as usize {
            play.update(STEP, &Controls::default(), world);
        }
    };
    run(play, 3.0);
    let Some(boat) = play.boat else { return Err("no boat".into()) };
    // She hangs in the air beside it, looking across and down.
    let flat = super::hero::quaternion(Vec3::new(0.0, 1.0, 0.0), std::f32::consts::PI - boat.heading);
    let side = super::scatter::rotate(flat, Vec3::new(1.0, 0.0, 0.0));
    let feet = boat.position + side * 1.5 + Vec3::new(0.0, 0.5, 0.0);
    let heading = (-side.x).atan2(side.z);
    play.player.toggle_flight();
    let hover = |play: &mut Play| {
        (play.player.position, play.player.velocity, play.player.heading) = (feet, Vec3::ZERO, heading);
        (play.follow.yaw, play.follow.pitch) = (heading, -0.55);
    };
    let middle = boat.position + Vec3::new(0.0, 0.3, 0.0);
    let orbit = options.orbit.at(0.0);
    let near = (middle, 5.6, 2.0, orbit);
    // The blow is seen from her side of it, to show the blade and the parting.
    let struck = (middle + side * 0.5 + Vec3::new(0.0, 0.3, 0.0), 6.0, 2.4, orbit - 105.0);
    let frame = |index: usize| directory.join(format!("{index}.png"));
    hover(play);
    run(play, 0.1);
    hover(play);
    shoot(options, world, renderer, play, struck, &frame(0))?;
    play.cleave();
    for _ in 0..(super::hero::STRIKE_MOMENT / STEP) as usize + 12 {
        hover(play);
        play.update(STEP, &Controls::default(), world);
    }
    if play.wreck.is_none() {
        return Err("the blade missed".into());
    }
    shoot(options, world, renderer, play, struck, &frame(1))?;
    // Away she goes, so as not to hide what follows.
    play.player.position = feet + side * 30.0;
    for (index, seconds, view) in [
        (2, 0.7, near),
        (3, 2.6, (middle, 5.6, 1.6, orbit)),
        (4, 2.4, (middle, 5.0, 2.2, orbit)),
        (5, 12.0, (middle - Vec3::new(0.0, 1.8, 0.0), 2.2, 6.5, orbit)),
    ] {
        run(play, seconds);
        shoot(options, world, renderer, play, view, &frame(index))?;
    }
    Ok(())
}

/// Plays the scripted tour, rendering every simulation step from shortly
/// before `span` so that temporal filtering and motion look as they do live.
fn film_tour(options: &Options, world: &World, renderer: &mut WorldRenderer, mut tour: Tour, span: Sweep) -> Result<(), String> {
    tour.play.player.sea = options.environment(0.0, 0.0).sea_level();
    let mut seen = Vec3::ZERO;
    let mut advance = |renderer: Option<&mut WorldRenderer>| {
        let camera = tour.advance(world);
        let t = ((tour.clock() - span.0) / (span.1 - span.0).max(1.0e-6)).clamp(0.0, 1.0);
        let time = 10.0 + tour.clock();
        tour.play.part_clouds(&options.environment(t, time), world);
        if let Some(renderer) = renderer {
            // Nothing of the last picture is of use after a jump.
            if (camera.position - std::mem::replace(&mut seen, camera.position)).length() > 30.0 {
                renderer.cut();
            }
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

/// Where a picture called `name` is saved.
fn picture(name: &str) -> PathBuf {
    PathBuf::from(format!("{name}.png"))
}

/// How much the corner of the window tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Brief,
    Full,
    Nothing,
}

impl Panel {
    fn next(self) -> Self {
        match self {
            Self::Brief => Self::Full,
            Self::Full => Self::Nothing,
            Self::Nothing => Self::Brief,
        }
    }
}

/// What to show over the picture from the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cover {
    Status(Panel),
    Menu(Page),
    Console,
}

/// Who listens to the keyboard.
#[derive(Clone, Debug)]
enum Focus {
    Game,
    Menu(Menu),
    Console,
}

/// Everything between the player and the game: keys, menu, console, status.
struct Front {
    focus: Focus,
    panel: Panel,
    console: Console,
    input: Input,
    pilot: Pilot,
    mousing: Mousing,
    sheet: Sheet,
    /// Seconds per frame, smoothed.
    frame: f32,
}

impl Front {
    fn new(options: &Options) -> Self {
        Self {
            focus: match options.overlay {
                Some(Cover::Menu(page)) => Focus::Menu(Menu::open(page)),
                Some(Cover::Console) => Focus::Console,
                _ => Focus::Game,
            },
            panel: match options.overlay {
                Some(Cover::Status(panel)) => panel,
                _ => Panel::Brief,
            },
            console: Console::default(),
            input: Input::default(),
            pilot: Pilot::default(),
            mousing: options.mousing,
            sheet: Sheet::default(),
            frame: 1.0 / 60.0,
        }
    }

    fn listen(&mut self, focus: Focus) {
        // Whatever was held down belongs to the one who listened before.
        self.input.clear();
        self.focus = focus;
    }

    fn placement(&self, size: (u32, u32)) -> Placement {
        match self.focus {
            Focus::Game if self.panel == Panel::Nothing => Placement::default(),
            Focus::Game => Placement::corner(size),
            _ => Placement::centred(size),
        }
    }

    /// Draws whatever text is due and hands it to the renderer.
    fn paint(&mut self, renderer: &mut WorldRenderer, world: &World, environment: &Environment, choice: &Choice, play: Option<&Play>, pace: Option<(String, bool)>) {
        match &self.focus {
            Focus::Menu(menu) => {
                let (mut choice, mut mousing) = (*choice, self.mousing);
                let meter = Meter { frame: self.frame, splats: renderer.stats().splats(), pace: pace.map(|(text, _)| text) };
                menu.draw(&mut self.sheet, &Settings { choice: &mut choice, mousing: &mut mousing }, &meter);
            }
            Focus::Console => self.console.draw(&mut self.sheet),
            Focus::Game => {
                let mut lines = status(renderer, world, environment, self.frame, play, self.panel == Panel::Full, pace.as_ref());
                let hint = play.and_then(|play| self.pilot.hint(play, world));
                lines.extend(hint.map(|hint| (hint, KEY)));
                if self.panel == Panel::Brief {
                    lines.push((
                        format!("{}: keys   {}: menu   {}: console", key_name(Action::Panel), key_name(Action::Menu), key_name(Action::Console)),
                        QUIET,
                    ));
                }
                self.sheet.note(&lines);
                if self.panel == Panel::Full {
                    let top = lines.len() as u32 * LINE + 7;
                    self.sheet.fill(0, top, 40 * ADVANCE, 250, PAPER);
                    menu::list(&mut self.sheet, 5, top + 6, &[Group::Moving, Group::Numbers]);
                }
            }
        }
        renderer.set_overlay(self.sheet.pixels(), self.placement(renderer.size()));
    }
}

/// Where a key is. Some keyboards report the ` next to the 1 as another key.
fn position(code: Scancode, letter: Option<Keycode>) -> Scancode {
    if letter == Some(Keycode::Backquote) { Scancode::Grave } else { code }
}

/// The mouse steers the view while it is caught, and is a pointer otherwise.
fn catch_mouse(mouse: &MouseUtil, caught: &mut bool, wanted: bool) {
    *caught = wanted;
    mouse.set_relative_mouse_mode(wanted);
}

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
    // The first frames, and those after a new size, draw everything at once,
    // so they are watched.
    let mut watched = 3;
    // Work for a slow GPU must not pile up, or the system resets it. It gets
    // one stage at a time until its frames are short enough to queue.
    let mut slow = false;
    surface.configure(&renderer.gpu.device, &configuration);

    let mut events = sdl.event_pump()?;
    let mouse = sdl.mouse();
    let typing = window.subsystem().text_input();
    typing.stop();
    let mut free = options.orbit(world, 0.0);
    let original = options.environment(0.0, 0.0);
    let mut environment = original;
    let mut choice = options.choice();
    let mut velocity = Vec3::ZERO;
    // Asking for a particular view starts with the free camera there.
    let mut following = options.position.is_none() && options.look.is_none();
    let (mut paused, mut lapse, mut captured, mut speed) = (false, false, false, 1.0);
    let mut play = Play::new(world);
    let mut camera = free;
    let mut gardener = Gardener::hire(world);
    let mut age = if gardener.is_some() { 0.02 } else { 1.0 };
    let mut full_grown = false;
    let mut front = Front::new(options);
    let places = places::all(world);
    let kinds = console::spawnable(world);
    let mut entered = options.console.clone();
    let mut previous = Instant::now();
    let mut overlay_due = Duration::ZERO;
    let mut screenshots = 0;

    'running: loop {
        let now = Instant::now();
        let elapsed = now - previous;
        previous = now;
        let real = elapsed.as_secs_f32().min(0.1);
        front.frame += (elapsed.as_secs_f32() - front.frame) * 0.08;

        let mut resized = false;
        let mut capture = None;
        let mut order = None;
        for event in events.poll_iter() {
            // Presses for the game, whichever hand they come from.
            let mut pressed = None;
            match event {
                Event::Quit { .. } => break 'running,
                Event::Window { win_event: WindowEvent::SizeChanged(..), .. } => resized = true,
                Event::Window { win_event: WindowEvent::FocusLost, .. } => {
                    front.input.clear();
                    if captured && matches!(front.focus, Focus::Game) {
                        front.listen(Focus::Menu(Menu::default()));
                        catch_mouse(&mouse, &mut captured, false);
                    }
                }
                Event::MouseMotion { x, y, .. } | Event::MouseButtonDown { x, y, mouse_btn: MouseButton::Left, .. }
                    if matches!(front.focus, Focus::Menu(_)) =>
                {
                    let ((width, height), (across, down)) = (window.vulkan_drawable_size(), window.size());
                    let ratio = (width as f32 / across.max(1) as f32, height as f32 / down.max(1) as f32);
                    let (x, y) = front.placement(renderer.size()).inside(x as f32 * ratio.0, y as f32 * ratio.1);
                    if let Focus::Menu(menu) = &mut front.focus {
                        match event {
                            Event::MouseMotion { .. } => menu.point(x, y),
                            _ => order = menu.click(x, y, &mut Settings { choice: &mut choice, mousing: &mut front.mousing }),
                        }
                        overlay_due = Duration::ZERO;
                    }
                }
                Event::MouseMotion { xrel, yrel, .. } if captured && matches!(front.focus, Focus::Game) => {
                    let (yaw, pitch) = front.mousing.turn(xrel, yrel, free.fov);
                    if following {
                        play.follow.turn(yaw, pitch);
                    } else {
                        free.turn(yaw, pitch);
                    }
                }
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, .. } if !captured && matches!(front.focus, Focus::Game) => {
                    catch_mouse(&mouse, &mut captured, true);
                }
                Event::MouseButtonDown { mouse_btn, .. } if captured && matches!(front.focus, Focus::Game) => {
                    pressed = front.input.press(Press::Mouse(mouse_btn));
                }
                Event::MouseButtonUp { mouse_btn, .. } => {
                    if let Some(action) = front.input.release(Press::Mouse(mouse_btn)) {
                        front.pilot.release(action, &play);
                    }
                }
                Event::MouseWheel { y, .. } if following && matches!(front.focus, Focus::Game) => {
                    play.follow.zoom = (play.follow.zoom * 0.86f32.powi(y)).clamp(0.7, 14.0);
                }
                Event::TextInput { text, .. } if matches!(front.focus, Focus::Console) => {
                    front.console.write(&text);
                    overlay_due = Duration::ZERO;
                }
                // Alt+Tab and the like are meant for someone else.
                Event::KeyDown { keymod, .. } if keymod.intersects(Mod::LALTMOD | Mod::LGUIMOD | Mod::RGUIMOD) => {}
                Event::KeyDown { scancode: Some(code), keycode, repeat, .. } => {
                    let code = position(code, keycode);
                    overlay_due = Duration::ZERO;
                    match &mut front.focus {
                        Focus::Game => pressed = front.input.press(Press::Key(code)).filter(|_| !repeat),
                        Focus::Menu(menu) => {
                            let key = match code {
                                Scancode::Up | Scancode::W => Some(menu::Key::Up),
                                Scancode::Down | Scancode::S | Scancode::Tab => Some(menu::Key::Down),
                                Scancode::Left | Scancode::A => Some(menu::Key::Left),
                                Scancode::Right | Scancode::D => Some(menu::Key::Right),
                                Scancode::Return | Scancode::KpEnter | Scancode::Space if !repeat => Some(menu::Key::Enter),
                                Scancode::Escape if !repeat => Some(menu::Key::Back),
                                _ => None,
                            };
                            let mut settings = Settings { choice: &mut choice, mousing: &mut front.mousing };
                            order = key.and_then(|key| menu.press(key, &mut settings)).or(order);
                        }
                        Focus::Console => match code {
                            Scancode::Escape | Scancode::Grave if !repeat => {
                                front.listen(Focus::Game);
                                typing.stop();
                            }
                            Scancode::Return | Scancode::KpEnter if !repeat => entered = Some(front.console.take()),
                            Scancode::Tab => front.console.complete(&places, &kinds),
                            _ => {
                                let edit = match code {
                                    Scancode::Backspace => Edit::Erase,
                                    Scancode::Delete => Edit::Delete,
                                    Scancode::Left => Edit::Left,
                                    Scancode::Right => Edit::Right,
                                    Scancode::Home => Edit::Home,
                                    Scancode::End => Edit::End,
                                    Scancode::Up => Edit::Older,
                                    Scancode::Down => Edit::Newer,
                                    _ => continue,
                                };
                                front.console.edit(edit);
                            }
                        },
                    }
                }
                Event::KeyUp { scancode: Some(code), keycode, .. } => {
                    if let Some(action) = front.input.release(Press::Key(position(code, keycode))) {
                        front.pilot.release(action, &play);
                    }
                }
                _ => {}
            }
            // Whatever was typed after this waits until it is done: on a slow
            // machine several presses arrive together.
            if order.is_some() || entered.is_some() {
                break;
            }
            let Some(action) = pressed else { continue };
            match action {
                Action::Menu => {
                    front.listen(Focus::Menu(Menu::default()));
                    catch_mouse(&mouse, &mut captured, false);
                }
                Action::Console => {
                    front.listen(Focus::Console);
                    typing.start();
                }
                Action::Panel => front.panel = front.panel.next(),
                Action::Lapse => lapse = !lapse,
                Action::Pause => paused = !paused,
                Action::FreeCamera => {
                    following = !following;
                    free = Camera { fov: free.fov, ..camera };
                    velocity = Vec3::ZERO;
                }
                Action::Screenshot => {
                    screenshots += 1;
                    capture = Some(picture(&format!("surfel-world-{screenshots:03}")));
                }
                Action::DebugView => renderer.debug = renderer.debug.next(),
                Action::LessDetail | Action::MoreDetail => {
                    choice.turn(&KNOBS[0], action == Action::MoreDetail);
                    front.pilot.say(format!("Detail: {}", choice.preset));
                }
                Action::Occlusion => choice.quality.occlusion_culling = !choice.quality.occlusion_culling,
                Action::Shadows => choice.quality.shadows = !choice.quality.shadows,
                Action::Grass => choice.quality.grass = !choice.quality.grass,
                Action::Regrow => (age, full_grown) = (0.02, false),
                Action::StartOver if !following => free = options.orbit(world, 0.0),
                _ if following => front.pilot.tap(action, &mut play, world),
                _ => {}
            }
        }
        if front.pilot.restarting() {
            order = Some(Order::Restart);
        }
        match order {
            Some(Order::Quit) => break 'running,
            Some(Order::Save) => {
                if let Focus::Menu(menu) = &mut front.focus {
                    let choices = menu.choices(&Settings { choice: &mut choice, mousing: &mut front.mousing });
                    menu.tell(settings::save(&choices).map_or_else(|error| error, |()| "saved in .env".to_owned()));
                }
            }
            Some(order) => {
                if order == Order::Restart {
                    entered = Some("reset".to_owned());
                }
                front.listen(Focus::Game);
                catch_mouse(&mouse, &mut captured, true);
                overlay_due = Duration::ZERO;
            }
            None => {}
        }
        if let Some(text) = entered.take() {
            let mut stage = Stage {
                world, play: &mut play, places: &places, environment: &mut environment, original: &original,
                choice: &mut choice, pace: &mut speed, errands: Vec::new(),
            };
            let answers = stage.enter(&text);
            let errands = stage.errands;
            front.console.answer(&answers);
            for errand in errands {
                match errand {
                    Errand::Shot(name) => {
                        screenshots += 1;
                        let path = picture(&name.unwrap_or_else(|| format!("surfel-world-{screenshots:03}")));
                        front.console.answer(&[(format!("Saved {}.", path.display()), true)]);
                        capture = Some(path);
                    }
                    Errand::Restarted => {
                        front.pilot = Pilot::default();
                        lapse = false;
                        free = options.orbit(world, 0.0);
                    }
                    Errand::Moved => {
                        // Whoever goes somewhere wants to see it.
                        following = true;
                        renderer.cut();
                    }
                }
            }
        }
        let retuned = choice != options.choice();
        if retuned {
            (options.preset, options.quality, options.target) = (choice.preset, choice.quality, choice.target);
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

        // The menu stops time; the console only takes the keyboard away.
        let halted = matches!(front.focus, Focus::Menu(_));
        let step = if halted { 0.0 } else { (real * speed).min(0.1) };
        if !halted {
            let input = &front.input;
            let controls = if following {
                front.pilot.drive(step, input, &mut play)
            } else {
                front.pilot.let_go(&mut play);
                let wish = Vec3::new(input.axis(Action::Right, Action::Left), input.axis(Action::Jump, Action::Crouch), input.axis(Action::Forward, Action::Back))
                    * if input.held(Action::Sprint) { 60.0 } else { 9.0 };
                velocity = velocity + (wish - velocity) * (1.0 - (-real * 9.0).exp());
                free.travel(velocity * real);
                free.collide(&world.terrain);
                Controls::default()
            };
            play.sea_state(&environment);
            play.tools.surf = Surf::of(&environment);
            play.wildlife.sense(&environment, &camera);
            play.part_clouds(&environment, world);
            let view = play.update(step, &controls, world);
            camera = if following { view } else { free };

            let hour = environment.hour
                + input.axis(Action::HourOn, Action::HourBack) * real * 1.5
                + if lapse { real * 0.6 } else { 0.0 };
            environment.day += hour.div_euclid(24.0);
            environment.hour = hour.rem_euclid(24.0);
            environment.season = (environment.season
                + input.axis(Action::SeasonOn, Action::SeasonBack) * real * 0.35
                + if lapse { real * 0.05 } else { 0.0 }).rem_euclid(4.0);
            environment.wind = (environment.wind + input.axis(Action::WindUp, Action::WindDown) * real * 0.6).clamp(0.0, 2.0);
            environment.cloudiness =
                (environment.cloudiness + input.axis(Action::CloudsUp, Action::CloudsDown) * real * 0.4).clamp(0.0, 1.0);
            if !paused {
                environment.time += step;
            }
        }
        renderer.apply(&play.edits());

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
            front.paint(&mut renderer, world, &environment, &choice, following.then_some(&play), pacing(options, &pace));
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
                    choice = options.choice();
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
        if let Some(path) = capture {
            // Without the text.
            renderer.set_overlay(&[], Placement::default());
            overlay_due = Duration::ZERO;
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

/// What a target frame rate has cost, and whether it is out of reach.
fn pacing(options: &Options, pace: &Pace) -> Option<(String, bool)> {
    let target = Some(options.target).filter(|target| *target > 0)?;
    Some((match (pace.steps(), pace.struggling) {
        (_, true) => format!("{target} fps is out of reach: lower the detail"),
        (0, _) => format!("For {target} fps: detail as chosen"),
        (steps, _) => format!("For {target} fps: detail {steps} of {} steps lower", Pace::STEPS),
    }, pace.struggling))
}

/// What the corner of the window says: one line, or all there is to know.
fn status(renderer: &WorldRenderer, world: &World, environment: &Environment, seconds: f32, play: Option<&Play>, full: bool, pace: Option<&(String, bool)>) -> Vec<(String, Ink)> {
    let stats = renderer.stats();
    let (width, height) = renderer.size();
    let season = console::season_name(environment.season);
    let doing = match play.map(|play| play.player.gait) {
        _ if play.is_some_and(Play::drinking) => "taking tea",
        _ if play.is_some_and(Play::aboard) => "in the boat",
        None => "free camera",
        Some(Gait::Ground) => "on foot",
        Some(Gait::Air) => "falling",
        Some(Gait::Glide) => "gliding",
        Some(Gait::Swim) => "swimming",
        Some(Gait::Fly) => "flying",
    };
    let drawn = match renderer.drawn_size() {
        drawn if drawn == (width, height) => String::new(),
        (width, height) => format!(" from {width}x{height}"),
    };
    let rate = format!("{:.0} fps  {:.1} ms", 1.0 / seconds.max(1.0e-4), seconds * 1000.0);
    let hour = console::clock(environment.hour);
    let mut lines = Vec::new();
    if full {
        lines.push((format!("{rate}  {width}x{height}{drawn}"), TITLE));
        lines.push((match world.virtual_surfels() as f64 {
            count if count < 1.0e9 => format!("{:.2} million virtual surfels", count / 1.0e6),
            count => format!("{:.2} billion virtual surfels", count / 1.0e9),
        }, PLAIN));
        lines.push((format!("{:.2} M splatted  {} + {} clusters", stats.splats() as f64 / 1.0e6, stats.clusters[0], stats.clusters[1]), PLAIN));
        if let Some(stages) = stats.stage_ms {
            lines.push((format!("GPU {:.1} ms: shadow {:.1} splat {:.1} light {:.1}",
                stages.iter().sum::<f32>(), stages[1], stages[2] + stages[4], stages[6]), PLAIN));
        }
        lines.push((format!("{hour} {season}  wind {:.1}  clouds {:.1}  {doing}", environment.wind, environment.cloudiness), PLAIN));
    } else {
        lines.push((format!("{rate}   {hour} {season}   {doing}"), PLAIN));
    }
    if let Some((text, struggling)) = pace.filter(|(_, struggling)| full || *struggling) {
        lines.push((text.clone(), if *struggling { ALERT } else { PLAIN }));
    }
    if stats.overflowed() {
        lines.push((format!("Too much to draw: press {} for less detail", key_name(Action::LessDetail)), ALERT));
    }
    if let Some(play) = play.filter(|play| play.warmth > 0.0) {
        lines.push((format!("Warmed by tea: {:.0} s", play.warmth), PLAIN));
    }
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
    fn detail_console_and_overlay_are_options_too() {
        let options = parse("detail=medium grass=off mouse=1.5 invert=on overlay=console console=time;fly").unwrap().unwrap();
        assert!(options.preset == "medium" && Quality { grass: true, ..options.quality } == Quality::medium());
        assert!(!options.quality.grass && options.mousing == Mousing { speed: 1.5, inverted: true });
        assert_eq!((options.overlay, options.console.as_deref()), (Some(Cover::Console), Some("time;fly")));
        assert!(parse("detail=huge").is_err() && parse("overlay=hat").is_err() && parse("mouse=0").is_err());
    }

    #[test]
    fn console_commands_carry_over_into_pictures() {
        let world = places::tests::island();
        let mut options = parse("shot=x.png clouds=0.1").unwrap().unwrap();
        let (mut play, mut console) = (Play::new(world), Console::default());
        options.obey("time 18:30; weather storm; tide low; go beach; shot y", world, &mut play, &mut console);
        assert_eq!((options.hour, options.tide), (Sweep(18.5, 18.5), Some(Sweep(-0.45, -0.45))));
        assert!(options.clouds.0 > 0.9 && options.season == Sweep(0.0, 0.0));
        let camera = options.camera(world);
        assert!((camera.position - play.player.position).length() < 8.0, "the camera did not come along");
        assert_eq!(options.shot, Some(PathBuf::from("x.png")), "shot= wins");
    }
}
