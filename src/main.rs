pub mod geometry;
mod types;
mod graphics;
mod events;
mod helpers;
mod renderer_mode;

use std::time::{Duration, Instant};
use async_std::print;
use async_std::task;
use geometry::demo::{build_surfel_demo_scene, material_color};
use graphics::cpu_renderer::CpuRenderer;
use graphics::gpu_renderer::GpuRenderer;
use graphics::surfel_renderer::{RenderSurfel, SurfelRenderer, SurfelVec3};
use graphics::gpu_surfel_renderer::GpuSurfelRenderer;
use regex::Regex;
use renderer_mode::{parse_renderer_mode, RendererMode};
use types::renderer::Renderer;
use std::env;
use sdl2::{
    render::{Canvas, TextureCreator},
    video::{Window, WindowContext},
};

use types::{view_state::ViewState, light::Light, event_callback::EventCallback};
use events::event_handler::EventHandler;

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 600;
const SCALE: f32 = 1000.0;
const FPS: u32 = 23;
const FRAME_DURATION: Duration = Duration::from_millis(1000 / FPS as u64);

fn cpu_surfel_renderer<'a>(
    canvas: Canvas<Window>,
    texture_creator: &'a TextureCreator<WindowContext>,
    surfels: &[RenderSurfel],
    legacy_teapot_lighting: bool,
) -> SurfelRenderer<'a> {
    if legacy_teapot_lighting {
        SurfelRenderer::new_legacy_lighting(canvas, texture_creator, surfels.to_vec())
    } else {
        SurfelRenderer::new(canvas, texture_creator, surfels.to_vec())
    }
}

/// Builds the selected renderer. An unavailable WGPU adapter or unsupported
/// device limits return the original SDL canvas and deterministically select
/// the matching CPU implementation; the scene data is unchanged.
async fn create_renderer<'a>(
    mode: RendererMode,
    canvas: Canvas<Window>,
    texture_creator: &'a TextureCreator<WindowContext>,
    initial_surfels: &[RenderSurfel],
    legacy_teapot_lighting: bool,
) -> Box<dyn Renderer<'a>> {
    match mode {
        RendererMode::LegacyCpu => Box::new(CpuRenderer::new(canvas, texture_creator)),
        RendererMode::LegacyGpu => {
            match GpuRenderer::try_new(canvas, texture_creator).await {
                Ok(renderer) => Box::new(renderer),
                Err((canvas, error)) => {
                    println!("RENDERER FALLBACK: {error}");
                    match mode.cpu_fallback() {
                        RendererMode::LegacyCpu => {
                            println!("RENDERER FALLBACK: using legacy CPU Pixel renderer.");
                            Box::new(CpuRenderer::new(canvas, texture_creator))
                        }
                        _ => unreachable!("legacy WGPU mode must fall back to legacy CPU"),
                    }
                }
            }
        }
        RendererMode::OrientedSurfelCpu => Box::new(cpu_surfel_renderer(
            canvas,
            texture_creator,
            initial_surfels,
            legacy_teapot_lighting,
        )),
        RendererMode::OrientedSurfelGpu => {
            match GpuSurfelRenderer::try_new(canvas, texture_creator, initial_surfels).await {
                Ok(renderer) => Box::new(renderer),
                Err((canvas, error)) => {
                    println!("RENDERER FALLBACK: {error}");
                    match mode.cpu_fallback() {
                        RendererMode::OrientedSurfelCpu => {
                            println!("RENDERER FALLBACK: using CPU oriented-surfel reference renderer.");
                            Box::new(cpu_surfel_renderer(
                                canvas,
                                texture_creator,
                                initial_surfels,
                                legacy_teapot_lighting,
                            ))
                        }
                        _ => unreachable!("native surfel WGPU mode must fall back to CPU surfels"),
                    }
                }
            }
        }
    }
}

fn field_scene_surfels(scene: &geometry::demo::SurfelDemoScene) -> Vec<RenderSurfel> {
    scene.samples.surfels.iter().map(|surfel| RenderSurfel {
        position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
        normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
        radius: surfel.radius,
        color: material_color(surfel.material_id),
    }).collect()
}

#[async_std::main]
async fn main() {
    let mut framerate_log = false;
    let mut gpu_info = false;
    let mut fullscreen = false;
    let mut field_demo = false;
    let mut teapot_only = false;
    let mut teapot_surfel_alias = false;
    let mut plain_teapot_alias = false;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;

    let width_regex = Regex::new(r"^w=(\d+)$").unwrap();
    let height_regex = Regex::new(r"^h=(\d+)$").unwrap();

    let args: Vec<String> = env::args().collect();
    let renderer_mode = parse_renderer_mode(&args[1..]).unwrap_or_else(|error| {
        eprintln!("{error}");
        eprintln!("Use renderer=legacy-gpu|legacy-cpu|surfel-cpu|surfel-gpu.");
        std::process::exit(2);
    });

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "gpu" | "cpu" => {}
            "surfel-demo" | "gpu-surfel-demo" => field_demo = true,
            "teapot" => {
                teapot_only = true;
                plain_teapot_alias = true;
            }
            "teapot-surfel" => {
                teapot_only = true;
                teapot_surfel_alias = true;
            }
            _ if arg.starts_with("renderer=") => {}
            "framerate" => framerate_log = true,
            "gpu-info" => gpu_info = true,
            "fullscreen" => fullscreen = true,
            _ if width_regex.is_match(arg) => {
                if let Some(caps) = width_regex.captures(arg) {
                    width = caps.get(1).map(|m| m.as_str().parse().unwrap());
                }
            }
            _ if height_regex.is_match(arg) => {
                if let Some(caps) = height_regex.captures(arg) {
                    height = caps.get(1).map(|m| m.as_str().parse().unwrap());
                }
            }
            _ => panic!(
                "Invalid argument: {}. Use renderer=legacy-gpu|legacy-cpu|surfel-cpu|surfel-gpu, gpu, cpu, surfel-demo, gpu-surfel-demo, teapot, teapot-surfel, gpu-info, framerate, fullscreen, w={{}}, or h={{}}.",
                arg
            ),
        }
    }

    if field_demo && teapot_only {
        panic!("Choose only one scene: 'surfel-demo' or 'teapot'/'teapot-surfel'.");
    }
    if plain_teapot_alias && teapot_surfel_alias {
        panic!("Choose either 'teapot' or 'teapot-surfel', not both.");
    }

    let sdl_context = sdl2::init().unwrap();
    let video_subsystem = sdl_context.video().unwrap();
    let display_mode = video_subsystem.desktop_display_mode(0).unwrap();

    let width = width.unwrap_or_else(|| {
        if fullscreen { display_mode.w as u32 } else { DEFAULT_WIDTH }
    });
    let height = height.unwrap_or_else(|| {
        if fullscreen { display_mode.h as u32 } else { DEFAULT_HEIGHT }
    });

    let scene_label = if field_demo {
        "Field Demo"
    } else if teapot_only {
        "Teapot"
    } else {
        "Default Scene"
    };
    let window_title = format!("Perfect Engine - {scene_label} - {}", renderer_mode.label());

    let window = if fullscreen {
        video_subsystem
            .window(&window_title, width, height)
            .vulkan()
            .fullscreen()
            .build()
            .unwrap()
    } else {
        video_subsystem
            .window(&window_title, width, height)
            .vulkan()
            .position_centered()
            .resizable()
            .build()
            .unwrap()
    };

    let canvas = window.into_canvas().present_vsync().build().unwrap();
    let texture_creator = canvas.texture_creator();
    let mut sample_count = 0usize;

    let mut renderer: Box<dyn Renderer<'_>> = if field_demo {
        let sampling_started = Instant::now();
        let scene = build_surfel_demo_scene()
            .unwrap_or_else(|error| panic!("Failed to build the implicit-field demo: {error}"));
        let sampling_duration = sampling_started.elapsed();
        let surfel_count = scene.samples.surfels.len();
        println!(
            "IMPLICIT FIELD: {} surfels, {} visited cells, max cell diagonal {:.3}, max residual {:.6}, build {:.2} ms",
            surfel_count,
            scene.samples.visited_cells,
            scene.samples.maximum_cell_diagonal,
            scene.samples.maximum_surface_residual,
            sampling_duration.as_secs_f64() * 1000.0,
        );
        println!(
            "MATERIAL COUNTS: sphere {}, rounded-box {}, capsule {}, cutout {}",
            scene.samples.surfels.iter().filter(|surfel| surfel.material_id == 1).count(),
            scene.samples.surfels.iter().filter(|surfel| surfel.material_id == 2).count(),
            scene.samples.surfels.iter().filter(|surfel| surfel.material_id == 3).count(),
            scene.samples.surfels.iter().filter(|surfel| surfel.material_id == 4).count(),
        );

        if renderer_mode.uses_oriented_surfels() {
            let surfels = field_scene_surfels(&scene);
            sample_count = surfels.len();
            println!("GEOMETRY PATH: adaptive field sampler -> oriented surfels");
            create_renderer(renderer_mode, canvas, &texture_creator, &surfels, false).await
        } else {
            let pixels = scene.to_legacy_pixels();
            sample_count = pixels.len();
            println!("GEOMETRY PATH: adaptive field sampler -> legacy Pixel records");
            let mut renderer = create_renderer(renderer_mode, canvas, &texture_creator, &[], false).await;
            renderer.load_pixels(pixels);
            renderer
        }
    } else if renderer_mode.uses_oriented_surfels() {
        let (surfels, count) = helpers::model_helper::load_msh_file_as_surfels(2).await;
        sample_count = count;
        println!("GEOMETRY PATH: MSH surface nodes/elements -> oriented surfels");
        create_renderer(
            renderer_mode,
            canvas,
            &texture_creator,
            &surfels,
            teapot_surfel_alias,
        ).await
    } else {
        create_renderer(renderer_mode, canvas, &texture_creator, &[], false).await
    };

    println!("RENDERER MODE: {}", renderer_mode.label());

    // The historical default scene retains its original geometry and ordering.
    // The surfel modes use element-derived teapot normals and adapt the cube's
    // normal-free Pixel samples as front-facing surfels through load_pixels().
    if !field_demo {
        if !teapot_only {
            let (pixels, count) = helpers::test_helper::generate_cube_pixels(1, 1_000_000, 23.0);
            sample_count += count;
            renderer.load_pixels(pixels);
        }

        if !renderer_mode.uses_oriented_surfels() {
            let (pixels, count) = helpers::model_helper::load_msh_file_with_texture(2).await;
            sample_count += count;
            renderer.load_pixels(pixels);
        }
    }

    if gpu_info {
        match renderer.diagnostics() {
            Some(info) => {
                println!("GPU ADAPTER: {}", info.adapter_name);
                println!("Backend: {}", info.backend);
                println!("Device type: {}", info.device_type);
                println!("Driver: {}", info.driver);
                println!("Driver info: {}", info.driver_info);
                println!("Vendor/device: {:#06x}/{:#06x}", info.vendor_id, info.device_id);
                println!("Max 2D texture dimension: {}", info.max_texture_dimension_2d);
                println!("Max storage binding: {} bytes", info.max_storage_buffer_binding_size);
                println!("Max buffer: {} bytes", info.max_buffer_size);
                println!(
                    "Max compute workgroups/dimension: {}",
                    info.max_compute_workgroups_per_dimension
                );
                println!("Max compute workgroup X: {}", info.max_compute_workgroup_size_x);
                println!(
                    "Max compute invocations/workgroup: {}",
                    info.max_compute_invocations_per_workgroup
                );
                println!("Enabled features: {}", info.enabled_features);
                println!("Timestamp queries: {}", info.adapter_supports_timestamp_queries);
            }
            None => println!("GPU adapter diagnostics are unavailable for this renderer."),
        }
    }

    let event_pump = sdl_context.event_pump().unwrap();
    let mut event_handler = EventHandler::new(event_pump);

    let mut view_state = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: if field_demo { 0.35 } else { 25.0 },
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z: 700.0,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 50.0,
        scale: SCALE,
    };
    let mut light = Light {
        x: 0.0,
        y: 0.0,
        z: 700.0,
        intensity: 500.0,
    };

    println!("\nFULLSCREEN:   {}\t\tWIDTH: {}\t\tHEIGHT: {}", fullscreen, width, height);
    println!("FPS LIMIT: {:5}\\t\\tSAMPLE COUNT: {:10}", FPS, sample_count);
    'running: loop {
        let process_start = Instant::now();

        let event_callback = event_handler.handle_events(&mut view_state, &mut light);
        match event_callback {
            Some(EventCallback::Quit) => break 'running,
            Some(EventCallback::Resized(w, h)) => {
                renderer.resize(w, h);
                view_state.scale = SCALE * (w as f32 / width as f32).min(h as f32 / height as f32);
            }
            None => {}
        }

        renderer.render(&view_state, &light);

        let process_duration = process_start.elapsed();
        if framerate_log {
            print!(
                "\rFRAME TIME: {:4}ms\t\tFRAME RATE: {:4}",
                process_duration.as_millis(),
                1000 / process_duration.as_millis().max(1)
            )
            .await;
        }
        if process_duration < FRAME_DURATION {
            task::sleep(FRAME_DURATION - process_duration).await;
        }
    }
}
