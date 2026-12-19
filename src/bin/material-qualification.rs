// Deterministic Phase 13 material / GGX CPU-vs-native-WGPU qualification.
// This binary uses the production material preparation, CPU frame renderer,
// native WGPU frame renderer, and shader pipeline. It creates no SDL window.

#[allow(dead_code)]
#[path = "../types/mod.rs"]
pub mod types;

#[allow(dead_code)]
#[path = "geometry_benchmark_graphics/mod.rs"]
pub mod graphics;

#[allow(dead_code)]
#[path = "../geometry/mod.rs"]
mod geometry;

use geometry::{
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, Surfel},
};
use graphics::gpu_surfel_renderer::{GpuStageTimings, GpuSurfelFrameRenderer};
use graphics::surfel_renderer::{
    MaterialRenderSurfel, ResolvedMaterialSurfel, SurfelFrameRenderer, SurfelVec3,
    resolve_material_surfel_records,
};
use image::{Rgba, RgbaImage, imageops::FilterType};
use std::{collections::BTreeMap, env, fs, path::PathBuf, time::Instant};
use types::{
    light::{Light, LightingModel},
    material::{Material, MaterialId, MaterialTable},
    view_state::ViewState,
};

const DEFAULT_WIDTH: u32 = 1280;
const DEFAULT_HEIGHT: u32 = 720;
const PIXELS_PER_WORLD_UNIT: f32 = 62.0;

#[derive(Clone, Copy, Debug)]
struct TimingStats {
    mean_ms: f64,
    median_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

#[derive(Clone, Copy, Debug)]
struct FrameMetrics {
    cpu_opaque_pixels: usize,
    gpu_opaque_pixels: usize,
    intersection_pixels: usize,
    union_pixels: usize,
    mask_iou: f64,
    cpu_reference_recall: f64,
    gpu_precision: f64,
    mean_absolute_byte_error: f64,
    mean_shading_byte_error_on_overlap: f64,
    max_byte_error: u8,
    different_bytes: usize,
}

fn argument(args: &[String], name: &str, default: &str) -> String {
    args.iter()
        .position(|value| value == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| default.to_owned())
}

fn parse_positive_u32(args: &[String], name: &str, default: u32) -> u32 {
    argument(args, name, &default.to_string())
        .parse::<u32>()
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or_else(|| panic!("{name} must be a positive integer"))
}

fn parse_nonnegative_usize(args: &[String], name: &str, default: usize) -> usize {
    argument(args, name, &default.to_string())
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("{name} must be a non-negative integer"))
}

fn parse_positive_usize(args: &[String], name: &str, default: usize) -> usize {
    argument(args, name, &default.to_string())
        .parse::<usize>()
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or_else(|| panic!("{name} must be a positive integer"))
}

fn summarize_timings(values: &[f64]) -> TimingStats {
    assert!(!values.is_empty());
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.partial_cmp(right).unwrap());
    let middle = sorted.len() / 2;
    let median = if sorted.len() % 2 == 0 {
        (sorted[middle - 1] + sorted[middle]) * 0.5
    } else {
        sorted[middle]
    };
    let p95_rank = sorted.len().saturating_mul(95).div_ceil(100).max(1);
    TimingStats {
        mean_ms: sorted.iter().sum::<f64>() / sorted.len() as f64,
        median_ms: median,
        p95_ms: sorted[p95_rank - 1],
        max_ms: *sorted.last().unwrap(),
    }
}

fn json_string(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}

fn bounds(center: Vec3, half_extent: Vec3) -> Aabb {
    Aabb::new(center - half_extent, center + half_extent)
        .expect("material qualification fixture bounds are valid")
}

fn append_surfels(
    output: &mut Vec<MaterialRenderSurfel>,
    surfels: &[Surfel],
    material_id: MaterialId,
) {
    output.extend(surfels.iter().map(|surfel| MaterialRenderSurfel {
        position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
        normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
        radius: surfel.radius,
        material_id,
    }));
}

fn sample_sphere(
    output: &mut Vec<MaterialRenderSurfel>,
    sampler: &AdaptiveSurfelSampler,
    center: Vec3,
    radius: f32,
    material_id: MaterialId,
) {
    let field = FieldProgram::sphere(center, radius, material_id.0)
        .expect("material qualification sphere construction failed");
    let sample_bounds = bounds(
        center,
        Vec3::new(radius + 0.12, radius + 0.12, radius + 0.12),
    );
    let sampled = sampler
        .sample(&field, sample_bounds)
        .expect("material qualification sphere sampling failed");
    append_surfels(output, &sampled.surfels, material_id);
}

fn build_material_table() -> (MaterialTable, BTreeMap<String, MaterialId>) {
    let fallback =
        Material::new([0.72, 0.72, 0.72], 1.0, 0.9, 0.0, 1.0).expect("fallback material is valid");
    let mut table = MaterialTable::with_default(fallback);
    let mut ids = BTreeMap::new();

    let specifications = [
        ("matte_dielectric", [0.72, 0.74, 0.78], 0.92, 0.0, 1.0, 1.0),
        (
            "mid_rough_dielectric",
            [0.72, 0.74, 0.78],
            0.45,
            0.0,
            1.0,
            1.0,
        ),
        (
            "polished_dielectric",
            [0.72, 0.74, 0.78],
            0.10,
            0.0,
            1.0,
            1.0,
        ),
        ("smooth_metal", [0.82, 0.52, 0.20], 0.12, 1.0, 1.0, 1.0),
        ("rough_metal", [0.82, 0.52, 0.20], 0.76, 1.0, 1.0, 1.0),
        (
            "boundary_dielectric",
            [0.78, 0.54, 0.22],
            0.28,
            0.0,
            1.0,
            1.0,
        ),
        ("boundary_metal", [0.78, 0.54, 0.22], 0.28, 1.0, 1.0, 1.0),
        ("thin_feature", [0.16, 0.78, 0.56], 0.62, 0.0, 0.8, 1.0),
        (
            "transparent_front",
            [0.18, 0.58, 0.92],
            0.18,
            0.0,
            1.0,
            0.42,
        ),
    ];

    for (name, color, roughness, metallic, specular, opacity) in specifications {
        let material = Material::new(color, opacity, roughness, metallic, specular)
            .expect("qualification material parameters are valid");
        let id = table
            .insert(material)
            .expect("qualification material table has available IDs");
        ids.insert(name.to_owned(), id);
    }

    (table, ids)
}

fn build_qualification_fixture() -> (Vec<ResolvedMaterialSurfel>, MaterialTable) {
    let (materials, ids) = build_material_table();
    let standard_sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.035))
        .expect("standard material qualification sampler is valid");
    let thin_sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.012))
        .expect("thin-feature material qualification sampler is valid");
    let mut input = Vec::new();

    // Five separate spheres form a perceptual-roughness sweep. Dielectrics and
    // metals are included so the CPU and GPU paths exercise both F0 policies.
    let roughness_sweep = [
        (-4.2, "matte_dielectric"),
        (-2.1, "mid_rough_dielectric"),
        (0.0, "polished_dielectric"),
        (2.1, "smooth_metal"),
        (4.2, "rough_metal"),
    ];
    for (center_x, material_name) in roughness_sweep {
        sample_sphere(
            &mut input,
            &standard_sampler,
            Vec3::new(center_x, 1.45, 0.0),
            0.66,
            ids[material_name],
        );
    }

    // Both material halves use the same sampled positions, normals, and radii.
    // Only the stable material ID changes at the x=0 plane.
    let boundary_center = Vec3::new(0.0, -0.20, 0.0);
    let boundary_radius = 0.78;
    let boundary_field = FieldProgram::sphere(
        boundary_center,
        boundary_radius,
        ids["boundary_dielectric"].0,
    )
    .expect("shared-boundary sphere construction failed");
    let boundary_bounds = bounds(boundary_center, Vec3::new(0.90, 0.90, 0.90));
    let boundary_samples = standard_sampler
        .sample(&boundary_field, boundary_bounds)
        .expect("shared-boundary sphere sampling failed");
    for surfel in &boundary_samples.surfels {
        let material_id = if surfel.position.x < boundary_center.x {
            ids["boundary_dielectric"]
        } else {
            ids["boundary_metal"]
        };
        append_surfels(&mut input, std::slice::from_ref(surfel), material_id);
    }

    // A narrow rounded strip exercises small projected support and the material
    // path without relying on the general field-demo silhouette.
    let thin_center = Vec3::new(-2.45, -2.05, 0.0);
    let thin_field = FieldProgram::rounded_box(
        thin_center,
        Vec3::new(0.92, 0.035, 0.24),
        0.012,
        ids["thin_feature"].0,
    )
    .expect("thin material feature construction failed");
    let thin_bounds = bounds(thin_center, Vec3::new(1.04, 0.16, 0.36));
    let thin_samples = thin_sampler
        .sample(&thin_field, thin_bounds)
        .expect("thin material feature sampling failed");
    append_surfels(&mut input, &thin_samples.surfels, ids["thin_feature"]);

    // The transparent front sphere overlaps an opaque rear sphere in screen
    // space. This keeps the Phase 11 nearest-opaque / single-transparent-layer
    // contract in the same capture as the new GGX lighting path.
    let overlap_center = Vec3::new(2.45, -2.02, 0.0);
    sample_sphere(
        &mut input,
        &standard_sampler,
        overlap_center,
        0.67,
        ids["matte_dielectric"],
    );
    sample_sphere(
        &mut input,
        &standard_sampler,
        overlap_center + Vec3::new(0.0, 0.0, 0.42),
        0.49,
        ids["transparent_front"],
    );

    let resolved = resolve_material_surfel_records(input, &materials);
    assert!(
        !resolved.is_empty(),
        "material qualification fixture is empty"
    );
    (resolved, materials)
}

fn qualification_view(angles: (f32, f32, f32), width: u32, height: u32) -> ViewState {
    let camera_z = 20.0;
    let scale = PIXELS_PER_WORLD_UNIT * camera_z;
    ViewState {
        angle_x: angles.0,
        angle_y: angles.1,
        angle_z: angles.2,
        c_angle_x: 0.0,
        c_angle_y: 0.0,
        c_angle_z: 0.0,
        l_angle_x: 0.0,
        l_angle_y: 0.0,
        l_angle_z: 0.0,
        camera_x: 0.0,
        camera_y: 0.0,
        camera_z,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 1.0,
        scale: scale
            * (width as f32 / DEFAULT_WIDTH as f32).min(height as f32 / DEFAULT_HEIGHT as f32),
    }
}

fn compare_frames(cpu: &[u8], gpu: &[u8]) -> FrameMetrics {
    assert_eq!(cpu.len(), gpu.len());
    assert_eq!(cpu.len() % 4, 0);

    let mut cpu_opaque_pixels = 0usize;
    let mut gpu_opaque_pixels = 0usize;
    let mut intersection_pixels = 0usize;
    let mut union_pixels = 0usize;
    let mut all_error_sum = 0u64;
    let mut overlapping_rgb_error_sum = 0u64;
    let mut overlapping_rgb_channels = 0usize;
    let mut max_byte_error = 0u8;
    let mut different_bytes = 0usize;

    for (cpu_pixel, gpu_pixel) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)) {
        let cpu_opaque = cpu_pixel[0] != 0;
        let gpu_opaque = gpu_pixel[0] != 0;
        cpu_opaque_pixels += cpu_opaque as usize;
        gpu_opaque_pixels += gpu_opaque as usize;
        intersection_pixels += (cpu_opaque && gpu_opaque) as usize;
        union_pixels += (cpu_opaque || gpu_opaque) as usize;

        for channel in 0..4 {
            let error = cpu_pixel[channel].abs_diff(gpu_pixel[channel]);
            all_error_sum += u64::from(error);
            max_byte_error = max_byte_error.max(error);
            different_bytes += (error != 0) as usize;
            if cpu_opaque && gpu_opaque && channel != 0 {
                overlapping_rgb_error_sum += u64::from(error);
                overlapping_rgb_channels += 1;
            }
        }
    }

    let mask_iou = if union_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / union_pixels as f64
    };
    let cpu_reference_recall = if cpu_opaque_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / cpu_opaque_pixels as f64
    };
    let gpu_precision = if gpu_opaque_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / gpu_opaque_pixels as f64
    };

    FrameMetrics {
        cpu_opaque_pixels,
        gpu_opaque_pixels,
        intersection_pixels,
        union_pixels,
        mask_iou,
        cpu_reference_recall,
        gpu_precision,
        mean_absolute_byte_error: all_error_sum as f64 / cpu.len() as f64,
        mean_shading_byte_error_on_overlap: if overlapping_rgb_channels == 0 {
            0.0
        } else {
            overlapping_rgb_error_sum as f64 / overlapping_rgb_channels as f64
        },
        max_byte_error,
        different_bytes,
    }
}

fn difference_image(cpu: &[u8], gpu: &[u8]) -> Vec<u8> {
    assert_eq!(cpu.len(), gpu.len());
    let mut output = Vec::with_capacity(cpu.len());
    for (cpu_pixel, gpu_pixel) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)) {
        let cpu_opaque = cpu_pixel[0] != 0;
        let gpu_opaque = gpu_pixel[0] != 0;
        let color = if cpu_opaque && !gpu_opaque {
            [255, 0, 0, 255]
        } else if !cpu_opaque && gpu_opaque {
            [0, 0, 255, 255]
        } else if cpu_pixel != gpu_pixel {
            [255, 255, 0, 255]
        } else {
            [0, 0, 0, 255]
        };
        output.extend_from_slice(&color);
    }
    output
}

fn save_frame(path: &PathBuf, width: u32, height: u32, frame: &[u8]) {
    assert_eq!(frame.len(), width as usize * height as usize * 4);
    let mut rgba = Vec::with_capacity(frame.len());
    for pixel in frame.chunks_exact(4) {
        // Both production surfel renderers expose A,B,G,R bytes on this target.
        rgba.extend_from_slice(&[pixel[3], pixel[2], pixel[1], pixel[0]]);
    }
    image::RgbaImage::from_raw(width, height, rgba)
        .expect("frame dimensions match the image buffer")
        .save(path)
        .unwrap_or_else(|error| panic!("could not save {}: {error}", path.display()));
}

fn save_review_contact_sheet(output_directory: &PathBuf, width: u32, height: u32) -> PathBuf {
    // A single half-scale atlas makes CPU/GPU/difference review practical to
    // share while retaining the individual full-resolution captures.
    const VIEWS: [&str; 5] = ["front_key", "grazing_key", "rotated_key", "side_key", "back_key"];
    const COLUMNS: [&str; 3] = ["cpu", "gpu", "difference"];
    const GUTTER: u32 = 8;

    let tile_width = (width / 2).max(1);
    let tile_height = (height / 2).max(1);
    let sheet_width = tile_width * COLUMNS.len() as u32 + GUTTER * (COLUMNS.len() as u32 + 1);
    let sheet_height = tile_height * VIEWS.len() as u32 + GUTTER * (VIEWS.len() as u32 + 1);
    let mut sheet = RgbaImage::from_pixel(sheet_width, sheet_height, Rgba([24, 24, 24, 255]));

    for (row, view) in VIEWS.iter().enumerate() {
        for (column, kind) in COLUMNS.iter().enumerate() {
            let filename = format!("material-ggx-{view}-{kind}.png");
            let source_path = output_directory.join(&filename);
            let source = image::open(&source_path)
                .unwrap_or_else(|error| panic!("could not open {}: {error}", source_path.display()))
                .to_rgba8();
            let tile = image::imageops::resize(
                &source,
                tile_width,
                tile_height,
                FilterType::Triangle,
            );
            let x = GUTTER as i64 + column as i64 * (tile_width as i64 + GUTTER as i64);
            let y = GUTTER as i64 + row as i64 * (tile_height as i64 + GUTTER as i64);
            image::imageops::overlay(&mut sheet, &tile, x, y);
        }
    }

    let path = output_directory.join("material-qualification-review.png");
    sheet
        .save(&path)
        .unwrap_or_else(|error| panic!("could not save {}: {error}", path.display()));
    path
}

fn timing_json(stats: TimingStats) -> String {
    format!(
        "{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}}",
        stats.mean_ms, stats.median_ms, stats.p95_ms, stats.max_ms
    )
}

fn stage_timing_json(samples: &[GpuStageTimings]) -> String {
    if samples.is_empty() {
        return "null".to_owned();
    }
    let stats = |select: fn(&GpuStageTimings) -> f64| {
        timing_json(summarize_timings(
            &samples.iter().map(select).collect::<Vec<_>>(),
        ))
    };
    format!(
        concat!(
            "{{",
            "\"clear\":{},\"transform\":{},\"depth\":{},\"owner\":{},",
            "\"shade\":{},\"transparent_depth\":{},",
            "\"transparent_owner\":{},\"transparent_resolve\":{}",
            "}}"
        ),
        stats(|value| value.clear_ms),
        stats(|value| value.transform_ms),
        stats(|value| value.depth_ms),
        stats(|value| value.owner_ms),
        stats(|value| value.shade_ms),
        stats(|value| value.transparent_depth_ms),
        stats(|value| value.transparent_owner_ms),
        stats(|value| value.transparent_resolve_ms),
    )
}

fn run_qualification(
    args: &[String],
    surfels: &[ResolvedMaterialSurfel],
    materials: &MaterialTable,
) -> String {
    let width = parse_positive_u32(args, "--width", DEFAULT_WIDTH);
    let height = parse_positive_u32(args, "--height", DEFAULT_HEIGHT);
    let warmups = parse_nonnegative_usize(args, "--warmup-frames", 3);
    let measured = parse_positive_usize(args, "--measure-frames", 16);
    let output_directory = PathBuf::from(argument(
        args,
        "--output-dir",
        "results/phase13/material-qualification",
    ));
    fs::create_dir_all(&output_directory)
        .expect("could not create material qualification output directory");

    let cpu_prepare_started = Instant::now();
    let mut cpu = SurfelFrameRenderer::new_materials(surfels, width, height, true);
    cpu.set_lighting_model(LightingModel::Ggx);
    let cpu_preparation_ms = cpu_prepare_started.elapsed().as_secs_f64() * 1000.0;

    let gpu_init_started = Instant::now();
    let mut gpu = async_std::task::block_on(GpuSurfelFrameRenderer::try_new_profiled_materials(
        surfels, materials, width, height,
    ))
    .unwrap_or_else(|error| panic!("native WGPU material qualification setup failed: {error}"));
    gpu.set_lighting_model(LightingModel::Ggx);
    let gpu_initialization_ms = gpu_init_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(cpu.surfel_count(), gpu.surfel_count());
    let adapter = gpu.diagnostics();

    let views = [
        ("front_key", (0.0, 0.0, 0.0), (0.0, 0.0, 2.8)),
        ("grazing_key", (0.0, 0.0, 0.0), (3.6, 0.6, 1.0)),
        ("rotated_key", (0.42, 0.68, 0.18), (-2.8, 1.5, 2.2)),
        ("side_key", (1.20, 0.15, 0.0), (-3.0, 0.5, 1.2)),
        ("back_key", (0.0, 0.0, 0.0), (0.0, 0.0, -2.8)),
    ];

    let mut view_reports = Vec::with_capacity(views.len());
    for (view_name, angles, light_position) in views {
        let view = qualification_view(angles, width, height);
        let light = Light {
            x: light_position.0,
            y: light_position.1,
            z: light_position.2,
            intensity: 4.5,
        };

        for _ in 0..warmups {
            let _ = cpu.render(&view, &light);
            let _ = gpu.render(&view, &light);
        }

        let mut cpu_timings = Vec::with_capacity(measured);
        let mut gpu_timings = Vec::with_capacity(measured);
        let mut gpu_stage_samples = Vec::with_capacity(measured);
        let mut cpu_frame = Vec::new();
        let mut gpu_frame = Vec::new();

        for frame_index in 0..measured {
            if frame_index % 2 == 0 {
                let started = Instant::now();
                cpu_frame = cpu.render(&view, &light).to_vec();
                cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);

                let started = Instant::now();
                gpu_frame = gpu.render(&view, &light).to_vec();
                gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
            } else {
                let started = Instant::now();
                gpu_frame = gpu.render(&view, &light).to_vec();
                gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);

                let started = Instant::now();
                cpu_frame = cpu.render(&view, &light).to_vec();
                cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            if let Some(stages) = gpu.stage_timings() {
                gpu_stage_samples.push(stages);
            }
        }

        let metrics = compare_frames(&cpu_frame, &gpu_frame);
        let stem = format!("material-ggx-{view_name}");
        let cpu_path = output_directory.join(format!("{stem}-cpu.png"));
        let gpu_path = output_directory.join(format!("{stem}-gpu.png"));
        let difference_path = output_directory.join(format!("{stem}-difference.png"));
        save_frame(&cpu_path, width, height, &cpu_frame);
        save_frame(&gpu_path, width, height, &gpu_frame);
        let difference = difference_image(&cpu_frame, &gpu_frame);
        image::RgbaImage::from_raw(width, height, difference)
            .expect("difference frame dimensions match")
            .save(&difference_path)
            .unwrap_or_else(|error| {
                panic!("could not save {}: {error}", difference_path.display())
            });

        let cpu_stats = summarize_timings(&cpu_timings);
        let gpu_stats = summarize_timings(&gpu_timings);
        view_reports.push(format!(
            concat!(
                "{{",
                "\"view\":{},",
                "\"object_rotation_radians\":[{:.6},{:.6},{:.6}],",
                "\"light_position\":[{:.6},{:.6},{:.6}],\"light_intensity\":4.5,",
                "\"cpu_frame_ms\":{},\"gpu_frame_ms_including_readback\":{},",
                "\"gpu_compute_stage_ms\":{},",
                "\"cpu_opaque_pixels\":{},\"gpu_opaque_pixels\":{},",
                "\"intersection_pixels\":{},\"union_pixels\":{},",
                "\"mask_iou\":{:.8},\"cpu_reference_recall\":{:.8},\"gpu_precision\":{:.8},",
                "\"mean_absolute_byte_error\":{:.8},",
                "\"mean_shading_byte_error_on_overlap\":{:.8},",
                "\"max_byte_error\":{},\"different_bytes\":{},",
                "\"cpu_png\":{},\"gpu_png\":{},\"difference_png\":{}",
                "}}"
            ),
            json_string(view_name),
            angles.0,
            angles.1,
            angles.2,
            light_position.0,
            light_position.1,
            light_position.2,
            timing_json(cpu_stats),
            timing_json(gpu_stats),
            stage_timing_json(&gpu_stage_samples),
            metrics.cpu_opaque_pixels,
            metrics.gpu_opaque_pixels,
            metrics.intersection_pixels,
            metrics.union_pixels,
            metrics.mask_iou,
            metrics.cpu_reference_recall,
            metrics.gpu_precision,
            metrics.mean_absolute_byte_error,
            metrics.mean_shading_byte_error_on_overlap,
            metrics.max_byte_error,
            metrics.different_bytes,
            json_string(&cpu_path.to_string_lossy()),
            json_string(&gpu_path.to_string_lossy()),
            json_string(&difference_path.to_string_lossy()),
        ));
    }

    let contact_sheet_path = save_review_contact_sheet(&output_directory, width, height);

    let material_records = materials.as_slice().iter().enumerate().map(|(index, material)| {
        format!(
            "{{\"id\":{},\"base_color\":[{:.6},{:.6},{:.6}],\"opacity\":{:.6},\"roughness\":{:.6},\"metallic\":{:.6},\"specular\":{:.6}}}",
            index,
            material.base_color()[0],
            material.base_color()[1],
            material.base_color()[2],
            material.opacity(),
            material.roughness(),
            material.metallic(),
            material.specular(),
        )
    }).collect::<Vec<_>>().join(",");

    let estimated_gpu_buffer_bytes = gpu.surfel_count() * (96 + 112)
        + width as usize * height as usize * 24
        + materials.as_slice().len() * 32;

    format!(
        concat!(
            "{{",
            "\"schema_version\":1,",
            "\"benchmark\":\"phase13_material_ggx_cpu_native_wgpu\",",
            "\"commit_sha\":{},\"build_profile\":{},",
            "\"lighting_model\":\"Ggx\",",
            "\"width\":{},\"height\":{},",
            "\"warmup_frames\":{},\"measured_frames\":{},",
            "\"source_material_surfel_count\":{},\"prepared_surfel_count\":{},",
            "\"material_table_bytes\":{},\"estimated_gpu_buffer_bytes\":{},",
            "\"cpu_preparation_ms\":{:.6},\"gpu_initialization_and_upload_ms\":{:.6},",
            "\"adapter\":{{\"name\":{},\"backend\":{},\"device_type\":{},\"driver\":{},\"driver_info\":{},",
            "\"vendor_id\":{},\"device_id\":{},\"timestamp_queries_supported\":{}}},",
            "\"fixtures\":[",
            "\"five-sphere-roughness-sweep\",",
            "\"shared-geometry-dielectric-metal-boundary\",",
            "\"thin-rounded-strip\",",
            "\"opaque-plus-transparent-overlap\"",
            "],",
            "\"review_contact_sheet_png\":{},",
            "\"review_contact_sheet_layout\":\"rows=front,grazing,rotated,side,back; columns=CPU,GPU,difference; half-resolution tiles\",",
            "\"material_table\":[{}],",
            "\"tangent_frame_note\":\"The existing orthonormal surfel tangent frame is exercised through rotated views; isotropic GGX intentionally does not consume tangent direction. Anisotropic GGX remains deferred.\",",
            "\"parity_gate\":\"measurement-only; approve a byte-error tolerance after reviewing captures on the target adapter\",",
            "\"gpu_timing_note\":\"GPU wall time includes compute submission and blocking frame readback. Stage durations are hardware timestamp queries when the adapter supports them.\",",
            "\"view_results\":[{}]",
            "}}"
        ),
        json_string(&argument(args, "--commit-sha", "local")),
        json_string(&argument(args, "--build-profile", "debug")),
        width,
        height,
        warmups,
        measured,
        surfels.len(),
        gpu.surfel_count(),
        materials.as_slice().len() * 32,
        estimated_gpu_buffer_bytes,
        cpu_preparation_ms,
        gpu_initialization_ms,
        json_string(&adapter.adapter_name),
        json_string(&adapter.backend),
        json_string(&adapter.device_type),
        json_string(&adapter.driver),
        json_string(&adapter.driver_info),
        adapter.vendor_id,
        adapter.device_id,
        adapter.adapter_supports_timestamp_queries,
        json_string(&contact_sheet_path.to_string_lossy()),
        material_records,
        view_reports.join(","),
    )
}

fn main() {
    let args = env::args().collect::<Vec<_>>();
    if args.iter().any(|value| value == "--help" || value == "-h") {
        println!(
            "Phase 13 material qualification\n\
             cargo run --release --bin material-qualification -- [options]\n\
             --width N --height N --warmup-frames N --measure-frames N\n\
             --output-dir PATH --commit-sha SHA --build-profile NAME"
        );
        return;
    }

    let (surfels, materials) = build_qualification_fixture();
    let report = run_qualification(&args, &surfels, &materials);
    let output_directory = PathBuf::from(argument(
        &args,
        "--output-dir",
        "results/phase13/material-qualification",
    ));
    fs::create_dir_all(&output_directory)
        .expect("could not create material qualification output directory");
    let report_path = output_directory.join("material-qualification.json");
    fs::write(&report_path, &report)
        .unwrap_or_else(|error| panic!("could not write {}: {error}", report_path.display()));
    println!("Phase 13 material qualification: {}", report_path.display());
    print!("{report}");
}

#[cfg(test)]
mod tests {
    use super::{build_qualification_fixture, save_review_contact_sheet};
    use image::{Rgba, RgbaImage};
    use std::{collections::BTreeSet, fs};

    #[test]
    fn qualification_fixture_covers_roughness_boundary_thin_and_transparency_cases() {
        let (surfels, materials) = build_qualification_fixture();
        let ids = surfels
            .iter()
            .map(|surfel| surfel.material_id.0)
            .collect::<BTreeSet<_>>();
        assert!(surfels.len() > 100);
        assert_eq!(ids.len(), 9);
        assert!(ids.contains(&1) && ids.contains(&2) && ids.contains(&3));
        assert!(ids.contains(&4) && ids.contains(&5));
        assert!(ids.contains(&6) && ids.contains(&7));
        assert!(ids.contains(&8) && ids.contains(&9));
        assert_eq!(materials.as_slice().len(), 10);
        assert!(
            materials
                .resolve(
                    surfels
                        .iter()
                        .find(|surfel| surfel.material_id.0 == 9)
                        .unwrap()
                        .material_id
                )
                .opacity()
                < 1.0
        );
    }

    #[test]
    fn review_contact_sheet_uses_five_rows_and_three_columns() {
        const VIEWS: [&str; 5] = ["front_key", "grazing_key", "rotated_key", "side_key", "back_key"];
        const COLUMNS: [&str; 3] = ["cpu", "gpu", "difference"];
        let output_directory = std::env::temp_dir().join(format!(
            "perfectengine-material-review-{}",
            std::process::id()
        ));
        fs::create_dir_all(&output_directory).unwrap();

        for (row, view) in VIEWS.iter().enumerate() {
            for (column, kind) in COLUMNS.iter().enumerate() {
                let path = output_directory.join(format!("material-ggx-{view}-{kind}.png"));
                RgbaImage::from_pixel(
                    4,
                    4,
                    Rgba([row as u8, column as u8, 0, 255]),
                )
                .save(path)
                .unwrap();
            }
        }

        let contact_sheet = save_review_contact_sheet(&output_directory, 4, 4);
        let image = image::open(&contact_sheet).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (38, 58));
        assert_eq!(image.get_pixel(8, 8).0, [0, 0, 0, 255]);
        assert_eq!(image.get_pixel(18, 8).0, [0, 1, 0, 255]);
        assert_eq!(image.get_pixel(28, 48).0, [4, 2, 0, 255]);

        fs::remove_dir_all(output_directory).unwrap();
    }
}
