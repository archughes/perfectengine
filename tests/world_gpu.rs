//! End-to-end checks of the surfel world on whatever Vulkan device is present.
//! Without one (common in CI) they report that and pass vacuously.

use async_std::task::block_on;
use perfectengine::world::{
    camera::Camera,
    gpu::Gpu,
    renderer::{DebugView, Environment, FrameStats, Live, Quality, WorldRenderer},
    scenes::{Scene, World},
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn plain() -> Quality {
    Quality { temporal: false, shadow_resolution: 512, ..Quality::default() }
}

/// Renders a static view until occlusion culling has history to work with.
fn render(world: &World, camera: &Camera, quality: Quality, atomic64: bool) -> Option<(Vec<u8>, FrameStats)> {
    let gpu = match block_on(Gpu::new(&Gpu::instance(), None, atomic64)) {
        Ok(gpu) => gpu,
        Err(error) => {
            println!("SKIPPED: {error}");
            return None;
        }
    };
    let mut renderer = WorldRenderer::new(gpu, world, WIDTH, HEIGHT, quality).unwrap();
    let environment = Environment { hour: 14.0, ..Environment::default() };
    let mut image = Vec::new();
    for _ in 0..4 {
        let encoder = renderer.render(camera, &environment, &Live::default(), false);
        renderer.submit(encoder);
        image = renderer.read_image().unwrap();
    }
    Some((image, renderer.stats()))
}

/// Fraction of pixels differing by more than a just-visible step.
fn mismatch(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let differing = a
        .chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 4))
        .count();
    differing as f64 / (a.len() / 4) as f64
}

fn orchard() -> World {
    let mut world = World::build(&Scene::Stress(600), 3).unwrap();
    // Eye level inside the orchard: most trees hide behind other trees.
    world.camera.position.y = 8.0;
    world.camera.pitch = 0.02;
    world
}

#[test]
fn occlusion_culling_saves_work_without_changing_the_image() {
    let world = orchard();
    let Some((culled, with)) = render(&world, &world.camera, plain(), true) else { return };
    let (complete, without) =
        render(&world, &world.camera, Quality { occlusion_culling: false, ..plain() }, true).unwrap();
    let wrong = mismatch(&culled, &complete);
    let drawn = with.clusters[0] + with.clusters[1];
    println!("clusters {drawn} culled vs {} complete, mismatch {wrong:.5}", without.clusters[0]);
    assert!(!with.overflowed() && !without.overflowed());
    assert!(wrong < 0.002, "culling changed {:.3}% of pixels", wrong * 100.0);
    assert!(drawn < without.clusters[0], "culling removed nothing");
}

#[test]
fn both_visibility_paths_draw_the_same_image() {
    let world = orchard();
    let Some((wide, _)) = render(&world, &world.camera, plain(), true) else { return };
    let (narrow, _) = render(&world, &world.camera, plain(), false).unwrap();
    let wrong = mismatch(&wide, &narrow);
    println!("mismatch {wrong:.5}");
    assert!(wrong < 0.002, "32-bit fallback changed {:.3}% of pixels", wrong * 100.0);
}

/// Every pixel below the horizon shows a surfel, near and far, on both paths.
#[test]
fn the_sea_is_surfels_without_holes() {
    let world = World::build(&Scene::Stress(1), 3).unwrap();
    let mut camera = world.camera;
    (camera.position.x, camera.position.y, camera.position.z) = (3000.0, 6.0, 40.0);
    camera.pitch = 0.0;
    for atomic64 in [true, false] {
        let Ok(gpu) = block_on(Gpu::new(&Gpu::instance(), None, atomic64)) else { return };
        let mut renderer = WorldRenderer::new(gpu, &world, WIDTH, HEIGHT, plain()).unwrap();
        renderer.debug = DebugView::Surfels;
        for time in [0.0, 7.3] {
            let environment = Environment { hour: 14.0, wind: 1.0, time, ..Environment::default() };
            let encoder = renderer.render(&camera, &environment, &Live::default(), false);
            renderer.submit(encoder);
            let image = renderer.read_image().unwrap();
            let pixel = |x: u32, y: u32| &image[((y * WIDTH + x) * 4) as usize..][..3];
            let empty = pixel(WIDTH / 2, 4).to_vec();
            let holes = (HEIGHT / 2 + 4..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y))).filter(|&(x, y)| pixel(x, y) == empty).count();
            assert_eq!(holes, 0, "holes in the sea, 64-bit atomics: {atomic64}, time {time}");
        }
    }
}

#[test]
fn work_follows_the_screen_not_the_scene() {
    let sizes = [2_000, 40_000].map(|count| {
        let world = World::build(&Scene::Stress(count), 3).unwrap();
        let drawn = render(&world, &world.camera, plain(), true).map(|(_, stats)| stats.clusters[0] + stats.clusters[1]);
        (world.virtual_surfels(), drawn)
    });
    let [(few, Some(small)), (many, Some(large))] = sizes else { return };
    println!("{few} virtual surfels: {small} clusters; {many}: {large}");
    assert!(many > few * 15);
    assert!((large as f64) < small as f64 * 3.0, "{small} -> {large} clusters");
}
