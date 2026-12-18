#[allow(dead_code)]
#[path = "../types/mod.rs"]
pub mod types;

#[allow(dead_code)]
#[path = "phase12_visibility_graphics/mod.rs"]
pub mod graphics;

#[allow(dead_code)]
#[path = "../geometry/mod.rs"]
pub mod geometry;

use geometry::{
    demo::build_interactive_fixture_for_qualification,
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, Surfel},
    visibility::{
        ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityView,
    },
};
use graphics::surfel_renderer::{
    RenderSurfel, SurfelFrameRenderer, SurfelVec3,
};
use types::{
    light::Light,
    view_state::ViewState,
};
use std::{
    collections::HashSet,
    env,
    mem::size_of,
    time::Instant,
};

const FIXTURE_SWEEP: &[&str] = &[
    "Field Demo",
    "Sphere",
    "Rounded Box",
    "Capsule",
    "CSG Composite",
    "Hard Edge Box",
    "Narrow Bevel Box",
    "Thin Cross",
    "Thin Strip",
    "Thin Limit Slab",
    "Thin Rod",
    "Concave Notch",
    "Overlap Lobes",
    "Depth Scale",
    "Small Detail",
    "Lighting Material",
    "Independent Overlap Layers",
    "Procedural Object Scene",
    "Scale Sweep",
    "Closed Cavity Shell",
    "Enclosed Channel",
    "Coplanar Depth Tie",
    "Benchmark: Synthetic Sphere (350k)",
    "Benchmark: Synthetic Cube",
    "Benchmark: High Overlap",
    "Benchmark: Large Splats",
    "Benchmark: 8x Duplicate Overlap",
];

fn option(args: &[String], name: &str, default: &str) -> String {
    args.iter()
        .position(|argument| argument == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|argument| argument == name)
}

fn positive_f32(args: &[String], name: &str, default: f32) -> f32 {
    let value = option(args, name, &default.to_string());
    let parsed = value
        .parse::<f32>()
        .unwrap_or_else(|_| panic!("{name} must be a finite positive number"));
    assert!(parsed.is_finite() && parsed > 0.0, "{name} must be a finite positive number");
    parsed
}

fn field_for_shape(shape: &str) -> FieldProgram {
    match shape {
        "sphere" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1)
            .expect("sphere construction failed"),
        "rounded-box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.8, 0.65, 0.5),
            0.12,
            2,
        )
        .expect("rounded-box construction failed"),
        "capsule" => FieldProgram::capsule(
            Vec3::new(0.0, -0.65, 0.0),
            Vec3::new(0.0, 0.65, 0.0),
            0.42,
            3,
        )
        .expect("capsule construction failed"),
        _ => panic!("--shape must be sphere, rounded-box, or capsule"),
    }
}

fn renderer_authored_fixture(name: &str) -> Option<Vec<Surfel>> {
    match name {
        "Coplanar Depth Tie" => Some(
            [
                (1, 52.0),
                (2, 52.0),
                (3, 52.0),
            ]
            .iter()
            .map(|(material_id, radius)| Surfel {
                position: Vec3::ZERO,
                normal: Vec3::new(0.0, 0.0, 1.0),
                radius: *radius,
                material_id: *material_id,
            })
            .collect(),
        ),
        _ => None,
    }
}

fn build_fixture(name: &str, target_error: f32) -> Vec<Surfel> {
    if let Some(surfels) = renderer_authored_fixture(name) {
        return surfels;
    }
    build_interactive_fixture_for_qualification(name, target_error).unwrap_or_else(|error| {
        panic!(
            "Could not build Phase 12 fixture '{name}': {error}. \
             The transparency renderer-only fixture is excluded because its alpha values \
             are not represented by the current Surfel data type."
        )
    })
}

fn surfel_set(surfels: &[Surfel]) -> HashSet<(u32, u32, u32, u32, u32, u32, u32, u32)> {
    surfels
        .iter()
        .map(|surfel| (
            surfel.position.x.to_bits(),
            surfel.position.y.to_bits(),
            surfel.position.z.to_bits(),
            surfel.normal.x.to_bits(),
            surfel.normal.y.to_bits(),
            surfel.normal.z.to_bits(),
            surfel.radius.to_bits(),
            surfel.material_id,
        ))
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct ImageDifference {
    mask_iou: f64,
    reference_recall: f64,
    candidate_precision: f64,
    mean_absolute_byte_error: f64,
    mean_shading_byte_error: f64,
    /// Maximum difference in the leading alpha/coverage byte.
    max_alpha_error: u8,
    /// Maximum RGB difference where both reference and candidate pixels are covered.
    max_shading_byte_error: u8,
    /// Maximum difference across all RGBA bytes, retained for compatibility.
    max_byte_error: u8,
    different_bytes: usize,
    reference_pixels: usize,
    candidate_pixels: usize,
}

#[derive(Clone, Copy, Debug)]
struct ContourDifference {
    p95_pixels: f64,
}

#[derive(Clone, Copy, Debug)]
struct TemporalDifference {
    mean_fixed_motion_delta: f64,
    mean_adaptive_motion_delta: f64,
    mean_delta_divergence: f64,
    p95_delta_divergence: u16,
    max_delta_divergence: u16,
}

fn compare_images(reference: &[u8], candidate: &[u8]) -> Option<ImageDifference> {
    if reference.is_empty() || reference.len() != candidate.len() || reference.len() % 4 != 0 {
        return None;
    }

    let mut absolute_sum = 0u64;
    let mut max_byte_error = 0u8;
    let mut max_alpha_error = 0u8;
    let mut max_shading_byte_error = 0u8;
    let mut shading_error_sum = 0u64;
    let mut shading_channel_count = 0usize;
    let mut different_bytes = 0usize;
    let mut reference_pixels = 0usize;
    let mut candidate_pixels = 0usize;
    let mut intersection_pixels = 0usize;
    let mut union_pixels = 0usize;

    for (reference_pixel, candidate_pixel) in
        reference.chunks_exact(4).zip(candidate.chunks_exact(4))
    {
        let reference_opaque = reference_pixel[0] != 0;
        let candidate_opaque = candidate_pixel[0] != 0;
        if reference_opaque { reference_pixels += 1; }
        if candidate_opaque { candidate_pixels += 1; }
        if reference_opaque && candidate_opaque { intersection_pixels += 1; }
        if reference_opaque || candidate_opaque { union_pixels += 1; }
        if reference_opaque && candidate_opaque {
            for channel in 1..4 {
                let shading_delta =
                    reference_pixel[channel].abs_diff(candidate_pixel[channel]);
                shading_error_sum += u64::from(shading_delta);
                max_shading_byte_error = max_shading_byte_error.max(shading_delta);
                shading_channel_count += 1;
            }
        }

        max_alpha_error = max_alpha_error.max(reference_pixel[0].abs_diff(candidate_pixel[0]));

        for (&reference_byte, &candidate_byte) in
            reference_pixel.iter().zip(candidate_pixel.iter())
        {
            let delta = reference_byte.abs_diff(candidate_byte);
            absolute_sum += u64::from(delta);
            max_byte_error = max_byte_error.max(delta);
            if delta != 0 { different_bytes += 1; }
        }
    }

    Some(ImageDifference {
        mask_iou: if union_pixels == 0 {
            1.0
        } else {
            intersection_pixels as f64 / union_pixels as f64
        },
        reference_recall: if reference_pixels == 0 {
            1.0
        } else {
            intersection_pixels as f64 / reference_pixels as f64
        },
        candidate_precision: if candidate_pixels == 0 {
            1.0
        } else {
            intersection_pixels as f64 / candidate_pixels as f64
        },
        mean_absolute_byte_error: absolute_sum as f64 / reference.len() as f64,
        mean_shading_byte_error: if shading_channel_count == 0 {
            0.0
        } else {
            shading_error_sum as f64 / shading_channel_count as f64
        },
        max_alpha_error,
        max_shading_byte_error,
        max_byte_error,
        different_bytes,
        reference_pixels,
        candidate_pixels,
    })
}

fn contour_points(frame: &[u8], width: u32, height: u32) -> Vec<(i32, i32)> {
    let opaque = |x: i32, y: i32| -> bool {
        x >= 0
            && y >= 0
            && x < width as i32
            && y < height as i32
            && frame[(y as usize * width as usize + x as usize) * 4] != 0
    };

    let mut points = Vec::new();
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            if !opaque(x, y) {
                continue;
            }
            let boundary = [
                (-1, -1), (0, -1), (1, -1),
                (-1, 0),             (1, 0),
                (-1, 1),  (0, 1),  (1, 1),
            ]
            .iter()
            .any(|(dx, dy)| !opaque(x + dx, y + dy));
            if boundary {
                points.push((x, y));
            }
        }
    }
    points
}

fn contour_p95(
    reference: &[u8],
    candidate: &[u8],
    width: u32,
    height: u32,
) -> Option<ContourDifference> {
    if reference.len() != candidate.len()
        || reference.len() != width as usize * height as usize * 4
    {
        return None;
    }
    let reference_contour = contour_points(reference, width, height);
    let candidate_contour = contour_points(candidate, width, height);
    if reference_contour.is_empty() || candidate_contour.is_empty() {
        return None;
    }

    let mut distances = Vec::with_capacity(reference_contour.len() + candidate_contour.len());
    for (source, target) in [
        (reference_contour.as_slice(), candidate_contour.as_slice()),
        (candidate_contour.as_slice(), reference_contour.as_slice()),
    ] {
        for &(x, y) in source {
            let nearest_squared = target
                .iter()
                .map(|&(other_x, other_y)| {
                    let dx = (x - other_x) as f64;
                    let dy = (y - other_y) as f64;
                    dx * dx + dy * dy
                })
                .fold(f64::INFINITY, f64::min);
            distances.push(nearest_squared.sqrt());
        }
    }
    distances.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let rank = (distances.len() * 95).div_ceil(100).max(1);
    Some(ContourDifference {
        p95_pixels: distances[rank - 1],
    })
}

fn render_surfels(surfels: &[Surfel]) -> Vec<RenderSurfel> {
    surfels
        .iter()
        .map(|surfel| {
            let color = geometry::demo::material_color(surfel.material_id);
            RenderSurfel {
                position: SurfelVec3::new(
                    surfel.position.x,
                    surfel.position.y,
                    surfel.position.z,
                ),
                normal: SurfelVec3::new(
                    surfel.normal.x,
                    surfel.normal.y,
                    surfel.normal.z,
                ),
                radius: surfel.radius,
                color,
            }
        })
        .collect()
}

fn render_view_state(angles: (f32, f32, f32), projection_scale: f32) -> ViewState {
    const CAMERA_Z: f32 = 700.0;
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
        camera_z: CAMERA_Z,
        ref_x: 0.0,
        ref_y: 0.0,
        ref_z: 0.0,
        z_offset: 0.05,
        scale: projection_scale * CAMERA_Z,
    }
}

fn render_cpu_frame(
    surfels: &[Surfel],
    angles: (f32, f32, f32),
    light_position: (f32, f32, f32),
    projection_scale: f32,
) -> Vec<u8> {
    const WIDTH: u32 = 800;
    const HEIGHT: u32 = 600;
    let render_surfels = render_surfels(surfels);
    let view = render_view_state(angles, projection_scale);
    let light = Light {
        x: light_position.0,
        y: light_position.1,
        z: light_position.2,
        intensity: 3.5,
    };
    let mut renderer = SurfelFrameRenderer::new(&render_surfels, WIDTH, HEIGHT, true);
    renderer.render(&view, &light).to_vec()
}

fn compare_temporal_deltas(
    previous_fixed: &[u8],
    current_fixed: &[u8],
    previous_adaptive: &[u8],
    current_adaptive: &[u8],
) -> Option<TemporalDifference> {
    let length = previous_fixed.len();
    if length == 0
        || current_fixed.len() != length
        || previous_adaptive.len() != length
        || current_adaptive.len() != length
    {
        return None;
    }

    // Signed frame-to-frame channel changes preserve motion direction. The
    // divergence measures how differently adaptive rendering changes pixels
    // from the fixed-density reference between the same two camera poses.
    let mut fixed_motion_sum = 0u64;
    let mut adaptive_motion_sum = 0u64;
    let mut divergence_sum = 0u64;
    let mut divergence_histogram = [0usize; 511];
    let mut maximum_divergence = 0u16;

    for index in 0..length {
        let fixed_delta = current_fixed[index] as i16 - previous_fixed[index] as i16;
        let adaptive_delta =
            current_adaptive[index] as i16 - previous_adaptive[index] as i16;
        let fixed_motion = fixed_delta.unsigned_abs() as u64;
        let adaptive_motion = adaptive_delta.unsigned_abs() as u64;
        let divergence = (fixed_delta - adaptive_delta).unsigned_abs();

        fixed_motion_sum += fixed_motion;
        adaptive_motion_sum += adaptive_motion;
        divergence_sum += divergence as u64;
        divergence_histogram[divergence as usize] += 1;
        maximum_divergence = maximum_divergence.max(divergence as u16);
    }

    let rank = length.saturating_mul(95).div_ceil(100).max(1);
    let mut accumulated = 0usize;
    let mut p95_divergence = 0u16;
    for (value, count) in divergence_histogram.iter().copied().enumerate() {
        accumulated += count;
        if accumulated >= rank {
            p95_divergence = value as u16;
            break;
        }
    }

    Some(TemporalDifference {
        mean_fixed_motion_delta: fixed_motion_sum as f64 / length as f64,
        mean_adaptive_motion_delta: adaptive_motion_sum as f64 / length as f64,
        mean_delta_divergence: divergence_sum as f64 / length as f64,
        p95_delta_divergence: p95_divergence,
        max_delta_divergence: maximum_divergence,
    })
}

fn compare_cpu_renderings(
    fixed: &[Surfel],
    adaptive: &[Surfel],
    angles: (f32, f32, f32),
    light_position: (f32, f32, f32),
    projection_scale: f32,
) -> Option<(ImageDifference, Option<ContourDifference>)> {
    const WIDTH: u32 = 800;
    const HEIGHT: u32 = 600;
    let fixed_frame = render_cpu_frame(fixed, angles, light_position, projection_scale);
    let adaptive_frame = render_cpu_frame(adaptive, angles, light_position, projection_scale);
    let image = compare_images(&fixed_frame, &adaptive_frame)?;
    let contour = contour_p95(&fixed_frame, &adaptive_frame, WIDTH, HEIGHT);
    Some((image, contour))
}

fn benchmark_fixture(
    name: &str,
    surfels: Vec<Surfel>,
    projection_scale: f32,
    maximum_proxy_coverage_error_pixels: f32,
    render_comparison: bool,
    temporal_comparison: bool,
    maximum_depth_span: f32,
    minimum_normal_cosine: f32,
) {
    assert!(!surfels.is_empty(), "{name} produced no source surfels");

    let tree_started = Instant::now();
    let tree = SurfelClusterTree::build(
        &surfels,
        ClusterBuildConfig::default(),
    )
    .unwrap_or_else(|error| panic!("{name}: hierarchy construction failed: {error:?}"));
    let tree_build_ms = tree_started.elapsed().as_secs_f64() * 1000.0;

    let fixed_config = SelectionConfig {
        enable_cluster_collapse: false,
        ..SelectionConfig::default()
    };
    let adaptive_config = SelectionConfig {
        maximum_proxy_coverage_error_pixels: maximum_proxy_coverage_error_pixels,
        maximum_depth_span_world_units: maximum_depth_span,
        minimum_normal_cosine,
        ..SelectionConfig::default()
    };

    println!();
    println!("fixture={name}");
    println!(
        "source_surfels={} source_bytes={} hierarchy_nodes={} projection_scale={projection_scale:.5} max_proxy_coverage_error_px={maximum_proxy_coverage_error_pixels:.3} maximum_depth_span={maximum_depth_span:.5} minimum_normal_cosine={minimum_normal_cosine:.5} hierarchy_build_ms={tree_build_ms:.3}",
        surfels.len(),
        surfels.len() * size_of::<Surfel>(),
        tree.cluster_count(),
    );
    println!("view,visible_fixed,adaptive_output,reduction_pct,culled_clusters,collapsed_clusters,represented_surfels,fixed_query_ms,adaptive_query_ms");
    println!("gate_depth,view,depth,evaluated_visible,culled,accepted,collapse_disabled,depth_span,too_few_sources,material_mismatch,normal_cone,proxy_coverage_error,silhouette,invalid_normal,max_depth_span_world,max_proxy_coverage_error_px,min_normal_cone_cos,max_normal_cone_cos");
    if render_comparison {
        println!("image_view,view_name,mask_iou,reference_recall,candidate_precision,contour_p95_px,max_byte_error,max_alpha_error,max_shading_byte_error,mean_byte_error,mean_shading_byte_error,different_bytes,comparison_ms,reference_pixels,candidate_pixels");
    }

    let mut total_fixed = 0usize;
    let mut total_adaptive = 0usize;
    let mut total_fixed_ms = 0.0;
    let mut total_adaptive_ms = 0.0;

    let camera_views = [
        ("front", (0.0, 0.0, 0.0)),
        ("three-quarter", (0.35, 0.62, 0.12)),
        ("grazing", (1.28, 0.18, 0.0)),
        ("rotated", (-0.58, 0.92, 0.24)),
    ];
    let light_positions = [
        ("key", (250.0, 180.0, 320.0)),
        ("side", (-250.0, 100.0, 200.0)),
    ];
    let mut view_index = 0usize;

    for (view_name, angles) in camera_views {
        let view = VisibilityView::new(
            Vec3::new(angles.0, angles.1, angles.2),
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 700.0),
            0.05,
            projection_scale,
            800,
            600,
        );

        let fixed_started = Instant::now();
        let fixed = tree.select(view, fixed_config)
            .unwrap_or_else(|error| panic!("{name}: fixed selection failed: {error:?}"));
        let fixed_ms = fixed_started.elapsed().as_secs_f64() * 1000.0;

        let adaptive_started = Instant::now();
        let adaptive = tree.select(view, adaptive_config)
            .unwrap_or_else(|error| panic!("{name}: adaptive selection failed: {error:?}"));
        let adaptive_ms = adaptive_started.elapsed().as_secs_f64() * 1000.0;

        // Run diagnostics separately so counter collection and its small allocations
        // do not contaminate the fixed/adaptive selector timing comparison.
        let diagnostic = tree.select_with_diagnostics(view, adaptive_config)
            .unwrap_or_else(|error| panic!("{name}: diagnostic selection failed: {error:?}"));

        let reduction = if fixed.surfels.is_empty() {
            0.0
        } else {
            (1.0 - adaptive.surfels.len() as f64 / fixed.surfels.len() as f64) * 100.0
        };

        println!(
            "{view_index},{},{},{reduction:.2},{},{},{},{fixed_ms:.3},{adaptive_ms:.3}",
            fixed.surfels.len(),
            adaptive.surfels.len(),
            diagnostic.stats.culled_clusters,
            diagnostic.stats.collapsed_clusters,
            diagnostic.stats.represented_surfels,
        );
        for depth in &diagnostic.stats.rejections_by_depth {
            if depth.visited + depth.culled + depth.accepted == 0 {
                continue;
            }
            println!(
                "gate_depth,{view_index},{},{},{},{},{},{},{},{},{},{},{},{},{:.6},{:.6},{:.6},{:.6}",
                depth.depth,
                depth.visited,
                depth.culled,
                depth.accepted,
                depth.collapse_disabled,
                depth.depth_span,
                depth.too_few_sources,
                depth.material_mismatch,
                depth.normal_cone,
                depth.proxy_coverage_error,
                depth.silhouette,
                depth.invalid_representative_normal,
                depth.maximum_depth_span_world_units,
                depth.maximum_proxy_coverage_error_pixels,
                depth.minimum_normal_cone_cosine,
                depth.maximum_normal_cone_cosine,
            );
        }

        if render_comparison {
            for (light_name, light_position) in light_positions {
                let quality_started = Instant::now();
                let quality = compare_cpu_renderings(
                    &fixed.surfels,
                    &adaptive.surfels,
                    angles,
                    light_position,
                    projection_scale,
                );
                let quality_ms = quality_started.elapsed().as_secs_f64() * 1000.0;
                if let Some((image, contour)) = quality {
                    let contour_p95 = contour
                        .map(|value| format!("{:.3}", value.p95_pixels))
                        .unwrap_or_else(|| "n/a".to_string());
                    println!(
                        "image,{view_index},{view_name}-{light_name},{:.6},{:.6},{:.6},{contour_p95},{},{},{},{:.6},{:.6},{},{:.3},{},{}",
                        image.mask_iou,
                        image.reference_recall,
                        image.candidate_precision,
                        image.max_byte_error,
                        image.max_alpha_error,
                        image.max_shading_byte_error,
                        image.mean_absolute_byte_error,
                        image.mean_shading_byte_error,
                        image.different_bytes,
                        quality_ms,
                        image.reference_pixels,
                        image.candidate_pixels,
                    );
                } else {
                    println!("image,{view_index},{view_name}-{light_name},unavailable");
                }
            }
        }

        total_fixed += fixed.surfels.len();
        total_adaptive += adaptive.surfels.len();
        total_fixed_ms += fixed_ms;
        total_adaptive_ms += adaptive_ms;
        view_index += 1;
    }

    let total_reduction = if total_fixed == 0 {
        0.0
    } else {
        (1.0 - total_adaptive as f64 / total_fixed as f64) * 100.0
    };
    println!(
        "aggregate_visible_source_samples={total_fixed} aggregate_selected_samples={total_adaptive} aggregate_reduction_pct={total_reduction:.2}"
    );
    println!(
        "aggregate_fixed_query_ms={total_fixed_ms:.3} aggregate_adaptive_query_ms={total_adaptive_ms:.3}"
    );

    // This orbit is a deterministic transition diagnostic, not an image-space
    // popping metric. It exposes selector membership churn before adding hysteresis.
    println!("orbit_step,selected_count,jaccard_churn_pct,count_delta");
    if temporal_comparison {
        println!("temporal_step,mean_fixed_motion_delta,mean_adaptive_motion_delta,mean_delta_divergence,p95_delta_divergence,max_delta_divergence");
    }
    let mut previous: Option<HashSet<(u32, u32, u32, u32, u32, u32, u32, u32)>> = None;
    let mut previous_temporal_frames: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut maximum_count_delta = 0usize;
    let mut maximum_churn = 0.0_f64;
    let mut maximum_temporal_p95 = 0u16;
    let mut maximum_temporal_mean = 0.0_f64;

    for step in 0..32 {
        let angle = step as f32 * (std::f32::consts::TAU / 32.0);
        let view = VisibilityView::new(
            Vec3::new(0.0, angle, 0.0),
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 700.0),
            0.05,
            projection_scale,
            800,
            600,
        );
        let selected = tree.select(view, adaptive_config)
            .unwrap_or_else(|error| panic!("{name}: orbit selection failed: {error:?}"));
        let current = surfel_set(&selected.surfels);

        if temporal_comparison {
            let fixed = tree.select(view, fixed_config)
                .unwrap_or_else(|error| panic!("{name}: temporal fixed selection failed: {error:?}"));
            let angles = (0.0, angle, 0.0);
            let light_position = (250.0, 180.0, 320.0);
            let fixed_frame = render_cpu_frame(
                &fixed.surfels,
                angles,
                light_position,
                projection_scale,
            );
            let adaptive_frame = render_cpu_frame(
                &selected.surfels,
                angles,
                light_position,
                projection_scale,
            );

            if let Some((previous_fixed, previous_adaptive)) =
                previous_temporal_frames.as_ref()
            {
                if let Some(temporal) = compare_temporal_deltas(
                    previous_fixed,
                    &fixed_frame,
                    previous_adaptive,
                    &adaptive_frame,
                ) {
                    println!(
                        "temporal,{step},{:.6},{:.6},{:.6},{},{}",
                        temporal.mean_fixed_motion_delta,
                        temporal.mean_adaptive_motion_delta,
                        temporal.mean_delta_divergence,
                        temporal.p95_delta_divergence,
                        temporal.max_delta_divergence,
                    );
                    maximum_temporal_p95 = maximum_temporal_p95.max(
                        temporal.p95_delta_divergence,
                    );
                    maximum_temporal_mean = maximum_temporal_mean.max(
                        temporal.mean_delta_divergence,
                    );
                } else {
                    println!("temporal,{step},unavailable");
                }
            } else {
                println!("temporal,{step},unavailable");
            }
            previous_temporal_frames = Some((fixed_frame, adaptive_frame));
        }

        let (churn, count_delta) = if let Some(previous) = previous.as_ref() {
            let intersection = previous.intersection(&current).count();
            let union = previous.union(&current).count();
            let churn = if union == 0 {
                0.0
            } else {
                (1.0 - intersection as f64 / union as f64) * 100.0
            };
            let count_delta = previous.len().abs_diff(current.len());
            (churn, count_delta)
        } else {
            (0.0, 0)
        };

        println!("{step},{},{churn:.2},{count_delta}", current.len());
        maximum_count_delta = maximum_count_delta.max(count_delta);
        maximum_churn = maximum_churn.max(churn);
        previous = Some(current);
    }

    println!(
        "orbit_max_adjacent_count_delta={maximum_count_delta} orbit_max_jaccard_churn_pct={maximum_churn:.2}"
    );
    if temporal_comparison {
        println!(
            "temporal_max_adjacent_mean_delta_divergence={maximum_temporal_mean:.6} temporal_max_adjacent_p95_delta_divergence={maximum_temporal_p95}"
        );
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let target_error = positive_f32(&args, "--target-error", 0.15);
    let explicit_fixture = option(&args, "--fixture", "");
    let explicit_fixtures: Vec<String> = option(&args, "--fixtures", "")
        .split('|')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    assert!(
        explicit_fixture.is_empty() || explicit_fixtures.is_empty(),
        "Use either --fixture or --fixtures, not both"
    );
    assert!(
        !has_flag(&args, "--all-fixtures")
            || (explicit_fixture.is_empty() && explicit_fixtures.is_empty()),
        "Use --all-fixtures or an explicit fixture selection, not both"
    );
    let fixture_mode = has_flag(&args, "--all-fixtures")
        || !explicit_fixture.is_empty()
        || !explicit_fixtures.is_empty();
    // Phase 11 geometry fixtures are scaled by 100 for the live viewer.
    // 0.64 px per scaled world unit reproduces 64 px per original unit.
    // The legacy --shape inputs remain unit-scale and retain their 18 px/unit default.
    let default_projection_scale = if fixture_mode { 0.64 } else { 18.0 };
    let projection_scale = positive_f32(&args, "--projection-scale", default_projection_scale);
    let maximum_proxy_coverage_error_pixels = positive_f32(
        &args,
        "--maximum-proxy-coverage-error-pixels",
        positive_f32(&args, "--target-pixels", 2.0),
    );
    let maximum_depth_span = positive_f32(
        &args,
        "--maximum-depth-span",
        SelectionConfig::default().maximum_depth_span_world_units,
    );
    let minimum_normal_cosine = positive_f32(
        &args,
        "--minimum-normal-cosine",
        SelectionConfig::default().minimum_normal_cosine,
    );
    assert!(
        minimum_normal_cosine <= 1.0,
        "--minimum-normal-cosine must not exceed 1.0"
    );

    let temporal_comparison = has_flag(&args, "--temporal-comparison");

    if has_flag(&args, "--all-fixtures") {
        println!("Phase 12 full fixture selector sweep");
        println!("Included: geometry-backed Phase 11 fixtures and Phase 7/9/8 stress profiles.");
        println!("Excluded: Teapot/Cube assets (asset-loading path) and Transparency: Single Layer (alpha is not in Surfel).");
        if temporal_comparison {
            println!("Temporal image-space comparison enabled; the full fixture matrix will be substantially slower.");
        }
        for name in FIXTURE_SWEEP {
            let sampling_started = Instant::now();
            let surfels = build_fixture(name, target_error);
            let sampling_ms = sampling_started.elapsed().as_secs_f64() * 1000.0;
            println!("fixture_build_ms={sampling_ms:.3}");
            benchmark_fixture(
                name,
                surfels,
                projection_scale,
                maximum_proxy_coverage_error_pixels,
                has_flag(&args, "--render-comparison"),
                temporal_comparison,
                maximum_depth_span,
                minimum_normal_cosine,
            );
        }
    } else if !explicit_fixtures.is_empty() {
        println!("Phase 12 selected fixture batch: {}", explicit_fixtures.join(", "));
        for name in &explicit_fixtures {
            let sampling_started = Instant::now();
            let surfels = build_fixture(name, target_error);
            let sampling_ms = sampling_started.elapsed().as_secs_f64() * 1000.0;
            println!("fixture_build_ms={sampling_ms:.3}");
            benchmark_fixture(
                name,
                surfels,
                projection_scale,
                maximum_proxy_coverage_error_pixels,
                has_flag(&args, "--render-comparison"),
                temporal_comparison,
                maximum_depth_span,
                minimum_normal_cosine,
            );
        }
    } else {
        let surfels = if !explicit_fixture.is_empty() {
            let started = Instant::now();
            let samples = build_fixture(&explicit_fixture, target_error);
            println!(
                "fixture_build_ms={:.3}",
                started.elapsed().as_secs_f64() * 1000.0
            );
            samples
        } else {
            let shape = option(&args, "--shape", "rounded-box");
            let field = field_for_shape(&shape);
            let bounds = Aabb::new(
                Vec3::new(-1.5, -1.5, -1.5),
                Vec3::new(1.5, 1.5, 1.5),
            )
            .expect("benchmark bounds are valid");
            let mut sampler_config = SamplerConfig::for_error(target_error);
            sampler_config.max_surfels = 350_000;
            sampler_config.max_cells = 2_000_000;
            let sampler = AdaptiveSurfelSampler::new(sampler_config)
                .expect("sampler configuration is valid");

            let sampling_started = Instant::now();
            let sampled = sampler.sample(&field, bounds)
                .expect("field sampling failed; increase --target-error or inspect the field");
            let sampling_ms = sampling_started.elapsed().as_secs_f64() * 1000.0;
            println!("shape={shape} target_error={target_error:.5} fixture_build_ms={sampling_ms:.3}");
            sampled.surfels
        };

        let name = if !explicit_fixture.is_empty() {
            explicit_fixture
        } else {
            option(&args, "--shape", "rounded-box")
        };
        benchmark_fixture(
            &name,
            surfels,
            projection_scale,
            maximum_proxy_coverage_error_pixels,
            has_flag(&args, "--render-comparison"),
            temporal_comparison,
            maximum_depth_span,
            minimum_normal_cosine,
        );
    }

    println!();
    if has_flag(&args, "--render-comparison") || temporal_comparison {
        println!("NOTE: CPU image comparisons use the production off-screen oriented-surfel rasterizer against the visible fixed-density selection.");
        println!("NOTE: this still excludes native WGPU selection/upload/render costs and end-to-end presentation timing.");
    } else {
        println!("NOTE: selector-only CPU measurements; no rasterization or image-error comparison is included.");
    }
    println!("NOTE: orbit churn is a selector-membership diagnostic, not a perceptual popping score; do not add hysteresis solely from this metric.");
    if temporal_comparison {
        println!("NOTE: temporal delta divergence compares signed per-channel frame-to-frame changes in fixed-density and adaptive CPU renders; it is diagnostic and has no approved pass threshold.");
    }
}

#[cfg(test)]
mod tests {
    use super::{compare_images, compare_temporal_deltas, contour_p95};

    #[test]
    fn identical_cpu_frames_have_perfect_image_metrics() {
        let mut frame = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                let index = (y * 8 + x) * 4;
                frame[index] = 255;
                frame[index + 1] = 80;
                frame[index + 2] = 120;
                frame[index + 3] = 200;
            }
        }

        let metrics = compare_images(&frame, &frame).unwrap();
        assert_eq!(metrics.mask_iou, 1.0);
        assert_eq!(metrics.reference_recall, 1.0);
        assert_eq!(metrics.candidate_precision, 1.0);
        assert_eq!(metrics.mean_absolute_byte_error, 0.0);
        assert_eq!(metrics.mean_shading_byte_error, 0.0);
        assert_eq!(metrics.max_alpha_error, 0);
        assert_eq!(metrics.max_shading_byte_error, 0);
        assert_eq!(metrics.max_byte_error, 0);
        let contour = contour_p95(&frame, &frame, 8, 8).unwrap();
        assert_eq!(contour.p95_pixels, 0.0);
    }

    #[test]
    fn identical_temporal_sequences_have_zero_delta_divergence() {
        let previous = vec![0u8, 10, 30, 255, 20, 40, 60, 200];
        let current = vec![5u8, 15, 35, 250, 25, 35, 70, 210];
        let metrics = compare_temporal_deltas(
            &previous,
            &current,
            &previous,
            &current,
        ).unwrap();

        assert_eq!(metrics.mean_delta_divergence, 0.0);
        assert_eq!(metrics.p95_delta_divergence, 0);
        assert_eq!(metrics.max_delta_divergence, 0);
    }

    #[test]
    fn temporal_delta_divergence_detects_different_adaptive_motion() {
        let previous_fixed = vec![0u8, 20, 40, 255];
        let current_fixed = vec![10u8, 30, 50, 245];
        let previous_adaptive = vec![0u8, 20, 40, 255];
        let current_adaptive = vec![5u8, 35, 45, 240];
        let metrics = compare_temporal_deltas(
            &previous_fixed,
            &current_fixed,
            &previous_adaptive,
            &current_adaptive,
        ).unwrap();

        assert_eq!(metrics.mean_delta_divergence, 5.0);
        assert_eq!(metrics.p95_delta_divergence, 5);
        assert_eq!(metrics.max_delta_divergence, 5);
    }

    #[test]
    fn missing_candidate_coverage_is_reported_as_recall_loss() {
        let mut reference = vec![0u8; 4 * 4 * 4];
        let mut candidate = vec![0u8; 4 * 4 * 4];
        for x in 0..4 {
            for frame in [&mut reference, &mut candidate] {
                let index = (1 * 4 + x) * 4;
                frame[index] = 255;
            }
        }
        candidate[(1 * 4 + 3) * 4] = 0;

        let metrics = compare_images(&reference, &candidate).unwrap();
        assert_eq!(metrics.mask_iou, 0.75);
        assert_eq!(metrics.reference_recall, 0.75);
        assert_eq!(metrics.candidate_precision, 1.0);
        assert_eq!(metrics.max_alpha_error, 255);
        assert_eq!(metrics.max_shading_byte_error, 0);
    }

    #[test]
    fn coverage_and_shared_pixel_shading_errors_are_reported_separately() {
        let reference = vec![
            255, 10, 20, 30,
            255, 40, 50, 60,
        ];
        let candidate = vec![
            0, 0, 0, 0,
            255, 40, 200, 60,
        ];

        let metrics = compare_images(&reference, &candidate).unwrap();
        assert_eq!(metrics.max_byte_error, 255);
        assert_eq!(metrics.max_alpha_error, 255);
        assert_eq!(metrics.max_shading_byte_error, 150);
    }
}

