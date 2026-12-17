pub mod geometry;
mod types;
mod graphics;
mod events;
mod helpers;

use std::time::{Duration, Instant};
use async_std::print;
use async_std::task;
use geometry::demo::{build_surfel_demo_scene, material_color};
use graphics::cpu_renderer::CpuRenderer;
use graphics::gpu_renderer::GpuRenderer;
use graphics::surfel_renderer::{RenderSurfel, SurfelRenderer, SurfelVec3};
use graphics::gpu_surfel_renderer::GpuSurfelRenderer;
use regex::Regex;
use types::renderer::Renderer;
use std::env;

use types::{view_state::ViewState, light::Light, event_callback::EventCallback};
use events::event_handler::EventHandler;

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 600;
const SCALE: f32 = 1000.0;
const FPS: u32 = 23;
const FRAME_DURATION: Duration = Duration::from_millis(1000 / FPS as u64);

#[async_std::main]
async fn main() {
    let mut gpu_enabled = true;
    let mut backend_explicit = false;
    let mut framerate_log = false;
    let mut gpu_info = false;
    let mut fullscreen = false;
    let mut surfel_demo = false;
    let mut gpu_surfel_demo = false;
    let mut teapot_only = false;
    let mut teapot_surfel_mode = false;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;

    let width_regex = Regex::new(r"^w=(\d+)$").unwrap();
    let height_regex = Regex::new(r"^h=(\d+)$").unwrap();

    let args: Vec<String> = env::args().collect();
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "gpu" => {
                gpu_enabled = true;
                backend_explicit = true;
            }
            "cpu" => {
                gpu_enabled = false;
                backend_explicit = true;
            }
            "surfel-demo" => surfel_demo = true,
            "gpu-surfel-demo" => gpu_surfel_demo = true,
            "teapot" => teapot_only = true,
            "teapot-surfel" => teapot_surfel_mode = true,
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
                "Invalid argument: {}. Use 'gpu', 'cpu', 'surfel-demo', 'gpu-surfel-demo', 'teapot', 'teapot-surfel', 'gpu-info', 'framerate', 'fullscreen', 'w={{}}', or 'h={{}}'.",
                arg
            ),
        }
    }

    if (surfel_demo || gpu_surfel_demo) && (teapot_only || teapot_surfel_mode) {
        panic!("Choose only one scene: 'surfel-demo', 'gpu-surfel-demo', 'teapot', or 'teapot-surfel'.");
    }
    if surfel_demo && gpu_surfel_demo {
        panic!("Choose either the CPU reference 'surfel-demo' or native 'gpu-surfel-demo'.");
    }
    if teapot_only && teapot_surfel_mode {
        panic!("Choose either the original 'teapot' render or 'teapot-surfel'.");
    }

    // The CPU reference scenes default to CPU; gpu-surfel-demo is explicitly
    // native WGPU, while the default app remains on the legacy Pixel/WESL path.
    if (surfel_demo || teapot_surfel_mode) && !backend_explicit {
        gpu_enabled = false;
    }
    if teapot_surfel_mode && gpu_enabled {
        panic!("'teapot-surfel' currently requires the direct CPU surfel renderer; omit 'gpu'.");
    }
    if gpu_surfel_demo && backend_explicit && !gpu_enabled {
        panic!("'gpu-surfel-demo' requires WGPU; omit 'cpu'.");
    }

    let sdl_context = sdl2::init().unwrap();
    let video_subsystem = sdl_context.video().unwrap();
    let display_mode = video_subsystem.desktop_display_mode(0).unwrap();

    let width = if let Some(w) = width {
        w
    } else if fullscreen {
        display_mode.w as u32
    } else {
        DEFAULT_WIDTH
    };
    let height = if let Some(h) = height {
        h
    } else if fullscreen {
        display_mode.h as u32
    } else {
        DEFAULT_HEIGHT
    };

    let window_title = if gpu_surfel_demo {
        "Perfect Engine - Native WGPU Oriented Surfels"
    } else if teapot_surfel_mode {
        "Perfect Engine - Teapot Surfels"
    } else if teapot_only {
        "Perfect Engine - Original Teapot"
    } else if surfel_demo && gpu_enabled {
        "Perfect Engine - Surfel Pixel Adapter"
    } else if surfel_demo {
        "Perfect Engine - Oriented Surfels"
    } else {
        "Perfect Engine"
    };

    let window = if fullscreen {
        video_subsystem
            .window(window_title, width, height)
            .vulkan()
            .fullscreen()
            .build()
            .unwrap()
    } else {
        video_subsystem
            .window(window_title, width, height)
            .vulkan()
            .position_centered()
            .resizable()
            .build()
            .unwrap()
    };

    let canvas = window.into_canvas().present_vsync().build().unwrap();
    let texture_creator = canvas.texture_creator();
    let mut sample_count = 0usize;

    let mut renderer: Box<dyn Renderer<'_>> = if teapot_surfel_mode {
        let (surfels, count) = helpers::model_helper::load_msh_file_as_surfels(2).await;
        sample_count = count;
        println!(
            "TEAPOT SURFELS: {} oriented samples from the original MSH node set",
            count
        );
        println!("GEOMETRY PATH: tea_pot.stp -> mesh_output.msh nodes/elements -> oriented surfels");
        Box::new(SurfelRenderer::new_legacy_lighting(canvas, &texture_creator, surfels))
    } else if surfel_demo || gpu_surfel_demo {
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

        if gpu_surfel_demo {
            println!("GEOMETRY PATH: field sampler -> native GPU oriented-surfel buffers -> WGPU transform/raster/resolve");
            let surfels: Vec<RenderSurfel> = scene
                .samples
                .surfels
                .iter()
                .map(|surfel| RenderSurfel {
                    position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
                    normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                    radius: surfel.radius,
                    color: material_color(surfel.material_id),
                })
                .collect();
            sample_count = surfels.len();
            Box::new(GpuSurfelRenderer::new(canvas, &texture_creator, &surfels).await)
        } else if gpu_enabled {
            println!("GEOMETRY PATH: field sampler -> calibrated Pixel adapter -> existing WGPU renderer");
            let mut gpu = GpuRenderer::new(canvas, &texture_creator).await;
            let pixels = scene.to_legacy_pixels();
            sample_count = pixels.len();
            gpu.load_pixels(pixels);
            Box::new(gpu)
        } else {
            println!("GEOMETRY PATH: field sampler -> oriented surfel CPU renderer (uses surfel normals)");
            let surfels = scene
                .samples
                .surfels
                .iter()
                .map(|surfel| RenderSurfel {
                    position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
                    normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                    radius: surfel.radius,
                    color: material_color(surfel.material_id),
                })
                .collect();
            sample_count = surfel_count;
            Box::new(SurfelRenderer::new(canvas, &texture_creator, surfels))
        }
    } else if gpu_enabled {
        Box::new(GpuRenderer::new(canvas, &texture_creator).await)
    } else {
        Box::new(CpuRenderer::new(canvas, &texture_creator))
    };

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

    if !surfel_demo && !gpu_surfel_demo && !teapot_surfel_mode {
        if !teapot_only {
            let (pixels, count) = helpers::test_helper::generate_cube_pixels(1, 1_000_000, 23.0);
            sample_count += count;
            renderer.load_pixels(pixels);
        }

        // Opens the original .msh surface generated from tea_pot.stp.
        let (pixels, count) = helpers::model_helper::load_msh_file_with_texture(2).await;
        sample_count += count;
        renderer.load_pixels(pixels);
    }

    let event_pump = sdl_context.event_pump().unwrap();
    let mut event_handler = EventHandler::new(event_pump);

    let mut view_state = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: if surfel_demo || gpu_surfel_demo { 0.35 } else { 25.0 },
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
    println!("FPS LIMIT: {:5}\t\tSAMPLE COUNT: {:10}", FPS, sample_count);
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
