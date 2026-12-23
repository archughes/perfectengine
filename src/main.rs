use perfectengine::{events, geometry, graphics, helpers, renderer_mode, types};

use async_std::print;
use async_std::task;
use geometry::demo::{
    build_interactive_fixture, build_surfel_demo_scene, interactive_fixture_names,
};
use graphics::adaptive_surfel_renderer::AdaptiveSurfelRenderer;
use graphics::cpu_renderer::CpuRenderer;
use graphics::gpu_renderer::GpuRenderer;
use graphics::gpu_surfel_renderer::GpuSurfelRenderer;
use graphics::surfel_renderer::{MaterialRenderSurfel, RenderSurfel, SurfelRenderer, SurfelVec3};
use regex::Regex;
use renderer_mode::{RendererMode, parse_renderer_mode};
use sdl2::{
    render::{Canvas, TextureCreator},
    video::{Window, WindowContext},
};
use std::{
    env,
    sync::Arc,
    time::{Duration, Instant},
};
use types::hud::HudState;
use types::material::MaterialId;
use types::{pixel::Pixel, renderer::Renderer};

use events::event_handler::EventHandler;
use types::{
    event_callback::EventCallback,
    light::{Light, LightingModel},
    view_state::ViewState,
};

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 600;
const SCALE: f32 = 1000.0;
const DEFAULT_FPS_LIMIT: u32 = 60;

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
    force_gpu_fallback: bool,
) -> Box<dyn Renderer<'a> + 'a> {
    match mode {
        RendererMode::LegacyGpu if force_gpu_fallback => {
            println!("RENDERER FALLBACK: forced smoke-test fallback.");
            match mode.cpu_fallback() {
                RendererMode::LegacyCpu => {
                    println!("RENDERER FALLBACK: using legacy CPU Pixel renderer.");
                    Box::new(CpuRenderer::new(canvas, texture_creator))
                }
                _ => unreachable!("legacy WGPU mode must fall back to legacy CPU"),
            }
        }
        RendererMode::LegacyCpu => Box::new(CpuRenderer::new(canvas, texture_creator)),
        RendererMode::LegacyGpu => match GpuRenderer::try_new(canvas, texture_creator).await {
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
        },
        RendererMode::OrientedSurfelCpu => Box::new(cpu_surfel_renderer(
            canvas,
            texture_creator,
            initial_surfels,
            legacy_teapot_lighting,
        )),
        RendererMode::AdaptiveSurfelCpu => Box::new(AdaptiveSurfelRenderer::new(
            canvas,
            texture_creator,
            initial_surfels,
            legacy_teapot_lighting,
        )),
        RendererMode::OrientedSurfelGpu if force_gpu_fallback => {
            println!("RENDERER FALLBACK: forced smoke-test fallback.");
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
        RendererMode::OrientedSurfelGpu => {
            match GpuSurfelRenderer::try_new(canvas, texture_creator, initial_surfels).await {
                Ok(renderer) => Box::new(renderer),
                Err((canvas, error)) => {
                    println!("RENDERER FALLBACK: {error}");
                    match mode.cpu_fallback() {
                        RendererMode::OrientedSurfelCpu => {
                            println!(
                                "RENDERER FALLBACK: using CPU oriented-surfel reference renderer."
                            );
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

fn field_scene_surfels(scene: &geometry::demo::SurfelDemoScene) -> Vec<MaterialRenderSurfel> {
    scene
        .samples
        .surfels
        .iter()
        .map(|surfel| MaterialRenderSurfel {
            position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
            normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
            radius: surfel.radius,
            material_id: MaterialId(surfel.material_id),
        })
        .collect()
}

/// Small deterministic scene used by the Phase 10 launch/render/resize smoke runner.
fn renderer_smoke_data() -> (Vec<Pixel>, Vec<RenderSurfel>) {
    let count = 256usize;
    let mut pixels = Vec::with_capacity(count);
    let mut surfels = Vec::with_capacity(count);
    for index in 0..count {
        let angle = index as f32 * std::f32::consts::TAU / count as f32;
        let ring = 62.0 + (index % 7) as f32 * 5.0;
        let x = angle.cos() * ring;
        let y = angle.sin() * ring;
        let z = ((index % 17) as f32 - 8.0) * 4.0;
        let color = [
            0.25 + 0.7 * ((index * 17 % 251) as f32 / 250.0),
            0.25 + 0.7 * ((index * 37 % 241) as f32 / 240.0),
            0.25 + 0.7 * ((index * 67 % 239) as f32 / 238.0),
            1.0,
        ];
        let normal_length = (x * x + y * y + 225.0).sqrt().max(1.0e-6);
        let normal = SurfelVec3::new(x / normal_length, y / normal_length, 15.0 / normal_length);
        pixels.push(Pixel {
            id: 1,
            x,
            y,
            z,
            r: color[0],
            g: color[1],
            b: color[2],
            a: color[3],
            size_factor: 10.0,
        });
        surfels.push(RenderSurfel {
            position: SurfelVec3::new(x, y, z),
            normal,
            radius: 5.0,
            color,
        });
    }
    (pixels, surfels)
}

fn geometry_surfels_to_render(
    surfels: Vec<geometry::sampling::Surfel>,
) -> Vec<MaterialRenderSurfel> {
    surfels
        .into_iter()
        .map(|surfel| MaterialRenderSurfel {
            position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
            normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
            radius: surfel.radius,
            material_id: MaterialId(surfel.material_id),
        })
        .collect()
}

fn renderer_authored_fixture(scene_name: &str) -> Option<Vec<RenderSurfel>> {
    match scene_name {
        "Coplanar Depth Tie" => Some(
            [
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
            ]
            .iter()
            .map(|color| RenderSurfel {
                position: SurfelVec3::new(0.0, 0.0, 0.0),
                normal: SurfelVec3::new(0.0, 0.0, 1.0),
                radius: 52.0,
                color: *color,
            })
            .collect(),
        ),
        "Transparency: Single Layer" => Some(
            [
                (0.0, 0.0, -25.0, [0.0, 0.0, 1.0, 1.0]),
                (0.0, 0.0, 25.0, [1.0, 0.0, 0.0, 0.5]),
                (0.0, 0.0, 10.0, [0.0, 1.0, 0.0, 0.75]),
                (0.0, 0.0, -45.0, [1.0, 1.0, 0.0, 0.6]),
                (0.0, 0.0, 42.0, [1.0, 1.0, 1.0, 0.0]),
            ]
            .iter()
            .map(|(x, y, z, color)| RenderSurfel {
                position: SurfelVec3::new(*x, *y, *z),
                normal: SurfelVec3::new(0.0, 0.0, 1.0),
                radius: 62.0,
                color: *color,
            })
            .collect(),
        ),
        _ => None,
    }
}

async fn load_interactive_scene<'a>(
    renderer: &mut (dyn Renderer<'a> + 'a),
    renderer_mode: RendererMode,
    scene_name: &str,
) -> usize {
    renderer.clear_scene();

    match scene_name {
        "Default Scene (Teapot + Cube)" => {
            if renderer_mode.uses_oriented_surfels() {
                let (teapot_surfels, teapot_count) =
                    helpers::model_helper::load_msh_file_as_surfels(2).await;
                renderer.load_surfels(teapot_surfels);

                let (cube_pixels, cube_count) =
                    helpers::test_helper::generate_cube_pixels(1, 1_000_000, 23.0);
                renderer.load_pixels(cube_pixels);
                teapot_count + cube_count
            } else {
                let (cube_pixels, cube_count) =
                    helpers::test_helper::generate_cube_pixels(1, 1_000_000, 23.0);
                renderer.load_pixels(cube_pixels);

                let (teapot_pixels, teapot_count) =
                    helpers::model_helper::load_msh_file_with_texture(2).await;
                renderer.load_pixels(teapot_pixels);
                cube_count + teapot_count
            }
        }
        "Teapot" => {
            if renderer_mode.uses_oriented_surfels() {
                let (surfels, count) = helpers::model_helper::load_msh_file_as_surfels(2).await;
                renderer.load_surfels(surfels);
                count
            } else {
                let (pixels, count) = helpers::model_helper::load_msh_file_with_texture(2).await;
                renderer.load_pixels(pixels);
                count
            }
        }
        "Cube" => {
            let (pixels, count) = helpers::test_helper::generate_cube_pixels(1, 1_000_000, 23.0);
            renderer.load_pixels(pixels);
            count
        }
        "Field Demo" => {
            let scene = build_surfel_demo_scene()
                .unwrap_or_else(|error| panic!("Failed to build the implicit-field demo: {error}"));
            println!(
                "IMPLICIT FIELD: {} surfels, {} visited cells, max cell diagonal {:.3}, max residual {:.6}",
                scene.samples.surfels.len(),
                scene.samples.visited_cells,
                scene.samples.maximum_cell_diagonal,
                scene.samples.maximum_surface_residual,
            );
            let count = scene.samples.surfels.len();
            if renderer_mode == RendererMode::AdaptiveSurfelCpu {
                renderer.load_procedural_scene(
                    scene.procedural_scene,
                    scene.sampler_config,
                    scene.bounds,
                );
            } else {
                renderer.load_material_surfels(
                    field_scene_surfels(&scene),
                    geometry::demo::demo_material_table().clone(),
                );
            }
            count
        }
        _ => {
            if let Some(surfels) = renderer_authored_fixture(scene_name) {
                let count = surfels.len();
                renderer.load_surfels(surfels);
                return count;
            }

            let samples = build_interactive_fixture(scene_name)
                .unwrap_or_else(|error| panic!("Failed to build {scene_name}: {error}"));
            let surfels = geometry_surfels_to_render(samples);
            let count = surfels.len();
            renderer.load_material_surfels(surfels, geometry::demo::demo_material_table().clone());
            count
        }
    }
}

#[async_std::main]
async fn main() {
    let mut framerate_log = false;
    let mut gpu_info = false;
    let mut fullscreen = false;
    let mut fps_limit = DEFAULT_FPS_LIMIT;
    let mut field_demo = false;
    let mut teapot_only = false;
    let mut teapot_surfel_alias = false;
    let mut plain_teapot_alias = false;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut renderer_smoke = false;
    let mut smoke_test_frames: Option<u32> = None;
    let mut smoke_test_resize: Option<(u32, u32)> = None;
    let mut force_gpu_fallback = false;
    let mut lighting_model = LightingModel::Legacy;
    let mut initial_scene_index = 0usize;

    let width_regex = Regex::new(r"^w=(\d+)$").unwrap();
    let height_regex = Regex::new(r"^h=(\d+)$").unwrap();
    let fps_regex = Regex::new(r"^fps=(\d{1,4})$").unwrap();
    let smoke_frames_regex = Regex::new(r"^smoke-test-frames=(\d+)$").unwrap();
    let smoke_resize_regex = Regex::new(r"^smoke-test-resize=(\d+)x(\d+)$").unwrap();

    let args: Vec<String> = env::args().collect();
    let renderer_mode = parse_renderer_mode(&args[1..]).unwrap_or_else(|error| {
        eprintln!("{error}");
        eprintln!("Use renderer=legacy-gpu|legacy-cpu|surfel-cpu|surfel-adaptive-cpu|surfel-gpu.");
        std::process::exit(2);
    });

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "gpu" | "cpu" => {}
            "surfel-demo" | "gpu-surfel-demo" => {
                field_demo = true;
                initial_scene_index = 3;
            }
            "renderer-smoke" => renderer_smoke = true,
            "force-gpu-fallback" => force_gpu_fallback = true,
            "teapot" => {
                teapot_only = true;
                plain_teapot_alias = true;
                initial_scene_index = 1;
            }
            "teapot-surfel" => {
                teapot_only = true;
                teapot_surfel_alias = true;
                initial_scene_index = 1;
            }
            _ if arg.starts_with("renderer=") => {}
            "lighting=legacy" => lighting_model = LightingModel::Legacy,
            "lighting=ggx" => lighting_model = LightingModel::Ggx,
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
            _ if fps_regex.is_match(arg) => {
                fps_limit = fps_regex.captures(arg).unwrap()[1].parse().unwrap();
                if fps_limit == 0 {
                    panic!("fps must be greater than zero.");
                }
            }
            _ if smoke_frames_regex.is_match(arg) => {
                let frames = smoke_frames_regex.captures(arg).unwrap()[1]
                    .parse::<u32>()
                    .unwrap();
                if frames == 0 {
                    panic!("smoke-test-frames must be greater than zero.");
                }
                smoke_test_frames = Some(frames);
            }
            _ if smoke_resize_regex.is_match(arg) => {
                let caps = smoke_resize_regex.captures(arg).unwrap();
                let target_width = caps[1].parse::<u32>().unwrap();
                let target_height = caps[2].parse::<u32>().unwrap();
                if target_width == 0 || target_height == 0 {
                    panic!("smoke-test-resize dimensions must be greater than zero.");
                }
                smoke_test_resize = Some((target_width, target_height));
            }
            _ => panic!(
                "Invalid argument: {}. Use renderer=legacy-gpu|legacy-cpu|surfel-cpu|surfel-adaptive-cpu|surfel-gpu, lighting=legacy|ggx, gpu, cpu, surfel-demo, gpu-surfel-demo, teapot, teapot-surfel, gpu-info, framerate, fullscreen, fps={{}}, w={{}}, or h={{}}.",
                arg
            ),
        }
    }

    if lighting_model == LightingModel::Ggx
        && !matches!(
            renderer_mode,
            RendererMode::OrientedSurfelCpu | RendererMode::OrientedSurfelGpu
        )
    {
        panic!(
            "'lighting=ggx' currently requires renderer=surfel-cpu or renderer=surfel-gpu; legacy Pixel and adaptive CPU modes do not retain the material parameters required by the BRDF."
        );
    }

    if field_demo && (teapot_only || renderer_smoke) {
        panic!(
            "Choose only one scene: 'renderer-smoke', 'surfel-demo', or 'teapot'/'teapot-surfel'."
        );
    }
    if renderer_smoke && teapot_only {
        panic!("Choose only one scene: 'renderer-smoke' or 'teapot'/'teapot-surfel'.");
    }
    if plain_teapot_alias && teapot_surfel_alias {
        panic!("Choose either 'teapot' or 'teapot-surfel', not both.");
    }
    if renderer_smoke != smoke_test_frames.is_some() {
        panic!("'renderer-smoke' and 'smoke-test-frames=N' must be supplied together.");
    }
    if smoke_test_resize.is_some() && !renderer_smoke {
        panic!("'smoke-test-resize=WxH' is only valid with 'renderer-smoke'.");
    }
    if smoke_test_resize.is_some() && smoke_test_frames.unwrap_or(0) < 2 {
        panic!("At least two smoke-test frames are required to render after resize.");
    }
    if force_gpu_fallback && (!renderer_smoke || !renderer_mode.uses_gpu()) {
        panic!("'force-gpu-fallback' is only valid for GPU renderer-smoke runs.");
    }

    let sdl_context = sdl2::init().unwrap();
    let video_subsystem = sdl_context.video().unwrap();
    let display_mode = video_subsystem.desktop_display_mode(0).unwrap();

    let width = width.unwrap_or_else(|| {
        if fullscreen {
            display_mode.w as u32
        } else {
            DEFAULT_WIDTH
        }
    });
    let height = height.unwrap_or_else(|| {
        if fullscreen {
            display_mode.h as u32
        } else {
            DEFAULT_HEIGHT
        }
    });

    let scene_names = interactive_fixture_names();
    let scene_label = if renderer_smoke {
        "Renderer Smoke"
    } else {
        scene_names
            .get(initial_scene_index)
            .copied()
            .unwrap_or("Default Scene")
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

    let mut renderer: Box<dyn Renderer<'_>> = if renderer_smoke {
        let (pixels, surfels) = renderer_smoke_data();
        if renderer_mode.uses_oriented_surfels() {
            sample_count = surfels.len();
            create_renderer(
                renderer_mode,
                canvas,
                &texture_creator,
                &surfels,
                false,
                force_gpu_fallback,
            )
            .await
        } else {
            sample_count = pixels.len();
            let mut renderer = create_renderer(
                renderer_mode,
                canvas,
                &texture_creator,
                &[],
                false,
                force_gpu_fallback,
            )
            .await;
            renderer.load_pixels(pixels);
            renderer
        }
    } else {
        create_renderer(
            renderer_mode,
            canvas,
            &texture_creator,
            &[],
            teapot_surfel_alias,
            force_gpu_fallback,
        )
        .await
    };

    renderer.set_lighting_model(lighting_model);
    println!("REQUESTED RENDERER MODE: {}", renderer_mode.label());
    println!("LIGHTING MODEL: {:?}", lighting_model);

    if !renderer_smoke {
        let scene_name = scene_names[initial_scene_index];
        sample_count = load_interactive_scene(renderer.as_mut(), renderer_mode, scene_name).await;
        println!("ACTIVE SCENE: {scene_name} ({sample_count} samples)");
    }

    if gpu_info {
        match renderer.diagnostics() {
            Some(info) => {
                println!("GPU ADAPTER: {}", info.adapter_name);
                println!("Backend: {}", info.backend);
                println!("Device type: {}", info.device_type);
                println!("Driver: {}", info.driver);
                println!("Driver info: {}", info.driver_info);
                println!(
                    "Vendor/device: {:#06x}/{:#06x}",
                    info.vendor_id, info.device_id
                );
                println!(
                    "Max 2D texture dimension: {}",
                    info.max_texture_dimension_2d
                );
                println!(
                    "Max storage binding: {} bytes",
                    info.max_storage_buffer_binding_size
                );
                println!("Max buffer: {} bytes", info.max_buffer_size);
                println!(
                    "Max compute workgroups/dimension: {}",
                    info.max_compute_workgroups_per_dimension
                );
                println!(
                    "Max compute workgroup X: {}",
                    info.max_compute_workgroup_size_x
                );
                println!(
                    "Max compute invocations/workgroup: {}",
                    info.max_compute_invocations_per_workgroup
                );
                println!("Enabled features: {}", info.enabled_features);
                println!(
                    "Timestamp queries: {}",
                    info.adapter_supports_timestamp_queries
                );
            }
            None => println!("GPU adapter diagnostics are unavailable for this renderer."),
        }
    }

    let event_pump = sdl_context.event_pump().unwrap();
    let mut event_handler = EventHandler::new(event_pump);
    let scene_options: Arc<[String]> = scene_names
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>()
        .into();
    let mut hud = HudState::new(scene_options, initial_scene_index);
    hud.visible = !renderer_smoke;
    renderer.set_hud(hud.clone());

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

    println!(
        "\nFULLSCREEN:   {}\t\tWIDTH: {}\t\tHEIGHT: {}",
        fullscreen, width, height
    );
    println!("FPS LIMIT: {:5}\t\tSAMPLE COUNT: {:10}", fps_limit, sample_count);
    let frame_duration = Duration::from_secs(1) / fps_limit;
    if renderer_smoke {
        println!(
            "SMOKE TEST: rendering {} frames.",
            smoke_test_frames.unwrap()
        );
    }
    let mut rendered_frames = 0u32;
    let mut smoke_resize_applied = false;
    let mut fps_window_started = Instant::now();
    let mut fps_window_frames = 0u32;
    'running: loop {
        let process_start = Instant::now();
        fps_window_frames += 1;
        let fps_elapsed = fps_window_started.elapsed();
        if fps_elapsed >= Duration::from_millis(500) {
            let fps = (fps_window_frames as f64 / fps_elapsed.as_secs_f64()).round() as u32;
            fps_window_frames = 0;
            fps_window_started = Instant::now();
            hud.set_fps(fps);
        }
        renderer.set_hud(hud.clone());

        let event_callback = event_handler.handle_events(&mut view_state, &mut light, &mut hud);
        match event_callback {
            Some(EventCallback::Quit) => break 'running,
            Some(EventCallback::Resized(w, h)) if w > 0 && h > 0 => {
                renderer.resize(w, h);
                view_state.scale = SCALE * (w as f32 / width as f32).min(h as f32 / height as f32);
            }
            Some(EventCallback::Resized(_, _)) => {
                // SDL can report a zero-sized drawable while a window is minimized.
                // Keep the last valid render target until it becomes visible again.
            }
            Some(EventCallback::SceneSelected(index)) => {
                if let Some(scene_name) = scene_names.get(index) {
                    sample_count =
                        load_interactive_scene(renderer.as_mut(), renderer_mode, scene_name).await;
                    view_state.angle_x = 0.0;
                    view_state.angle_y = 0.0;
                    view_state.angle_z = 0.35;
                    view_state.camera_x = 0.0;
                    view_state.camera_y = 0.0;
                    view_state.camera_z = 700.0;
                    view_state.ref_x = 0.0;
                    view_state.ref_y = 0.0;
                    view_state.ref_z = 0.0;
                    println!("ACTIVE SCENE: {scene_name} ({sample_count} samples)");
                }
            }
            None => {}
        }

        renderer.set_hud(hud.clone());
        renderer.render(&view_state, &light);
        rendered_frames += 1;

        if !smoke_resize_applied {
            if let Some((resize_width, resize_height)) = smoke_test_resize {
                renderer.resize(resize_width, resize_height);
                view_state.scale = SCALE
                    * (resize_width as f32 / width as f32)
                        .min(resize_height as f32 / height as f32);
                smoke_resize_applied = true;
                println!("SMOKE RESIZE: {}x{} applied.", resize_width, resize_height);
            }
        }
        if renderer_smoke && rendered_frames >= smoke_test_frames.unwrap() {
            println!(
                "SMOKE TEST COMPLETE: {} frames rendered; renderer shut down cleanly.",
                rendered_frames
            );
            break 'running;
        }

        let process_duration = process_start.elapsed();
        if framerate_log {
            print!(
                "\rFRAME TIME: {:4}ms\t\tFRAME RATE: {:4}",
                process_duration.as_millis(),
                1000 / process_duration.as_millis().max(1)
            )
            .await;
        }
        if process_duration < frame_duration {
            task::sleep(frame_duration - process_duration).await;
        }
    }
}
