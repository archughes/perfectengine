// Compile the engine's real CPU projection path and an isolated WGPU field-query kernel.
// No SDL window or production renderer is created.
#[allow(dead_code)]
#[path = "../types/mod.rs"]
pub mod types;

#[allow(dead_code)]
#[path = "geometry_benchmark_graphics/mod.rs"]
pub mod graphics;

#[allow(dead_code)]
#[path = "geometry_benchmark_gpu/mod.rs"]
mod gpu_query;

#[allow(dead_code)]
#[path = "../geometry/mod.rs"]
mod geometry;

#[allow(dead_code)]
#[path = "../helpers/mod.rs"]
mod helpers;

use geometry::{
    cache::{ProceduralGeometry, SurfelCacheState},
    implicit::{FieldProgram, Vec3},
    sampled_sdf::SampledSdf,
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingResult, Surfel},
    scene::{ProceduralScene, SceneNode, SceneTransform},
};
use graphics::cpu_renderer::render_cpu_frame;
use graphics::gpu_surfel_renderer::{GpuStageTimings, GpuSurfelFrameRenderer};
use graphics::surfel_renderer::{RenderSurfel, SurfelFrameRenderer, SurfelVec3};
use std::{env, fs, mem::size_of, path::PathBuf, time::Instant};
use types::{light::Light, pixel::Pixel, view_state::ViewState};

const DEFAULT_REFERENCE_SAMPLES: usize = 2048;
const GOLDEN_ANGLE: f32 = 2.399_963_1;

fn argument(args: &[String], name: &str, default: &str) -> String {
    args.iter()
        .position(|value| value == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

fn positive_f32(args: &[String], name: &str, default: f32) -> f32 {
    argument(args, name, &default.to_string())
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or_else(|| panic!("{name} must be a finite positive number"))
}

fn positive_usize(args: &[String], name: &str, default: usize) -> usize {
    argument(args, name, &default.to_string())
        .parse::<usize>()
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or_else(|| panic!("{name} must be a positive integer"))
}

fn nonnegative_usize(args: &[String], name: &str, default: usize) -> usize {
    argument(args, name, &default.to_string())
        .parse::<usize>()
        .unwrap_or_else(|_| panic!("{name} must be a non-negative integer"))
}

fn parse_positive_f32_list(value: &str) -> Result<Vec<f32>, String> {
    let mut values = Vec::new();
    for token in value.split(',') {
        let parsed = token
            .trim()
            .parse::<f32>()
            .map_err(|_| format!("invalid numeric value: {token}"))?;
        if !parsed.is_finite() || parsed <= 0.0 {
            return Err(format!("value must be finite and positive: {token}"));
        }
        if values.contains(&parsed) {
            return Err(format!("duplicate value: {token}"));
        }
        values.push(parsed);
    }
    if values.is_empty() {
        return Err("at least one value is required".to_string());
    }
    Ok(values)
}

fn positive_f32_list(args: &[String], name: &str, default: &str) -> Vec<f32> {
    let value = argument(args, name, default);
    parse_positive_f32_list(&value).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn parse_positive_usize_list(value: &str) -> Result<Vec<usize>, String> {
    let mut values = Vec::new();
    for token in value.split(',') {
        let parsed = token
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid integer value: {token}"))?;
        if parsed < 2 {
            return Err(format!("resolution must be at least two: {token}"));
        }
        if values.contains(&parsed) {
            return Err(format!("duplicate resolution: {token}"));
        }
        values.push(parsed);
    }
    if values.is_empty() {
        return Err("at least one resolution is required".to_string());
    }
    Ok(values)
}

fn positive_usize_list(args: &[String], name: &str, default: &str) -> Vec<usize> {
    let value = argument(args, name, default);
    parse_positive_usize_list(&value).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn build_field(shape: &str) -> FieldProgram {
    match shape {
        "sphere" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "rounded-box" => FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.8, 0.65, 0.5), 0.15, 2),
        "capsule" => {
            FieldProgram::capsule(Vec3::new(0.0, -0.5, 0.0), Vec3::new(0.0, 0.5, 0.0), 0.4, 3)
        }
        "composite" => {
            let sphere = FieldProgram::sphere(Vec3::new(-0.25, 0.0, 0.0), 0.75, 1)
                .expect("composite sphere construction failed");
            let rounded_box = FieldProgram::rounded_box(
                Vec3::new(0.30, 0.0, 0.0),
                Vec3::new(0.65, 0.60, 0.55),
                0.12,
                2,
            )
            .expect("composite rounded-box construction failed");
            let capsule = FieldProgram::capsule(
                Vec3::new(0.0, -0.65, 0.0),
                Vec3::new(0.0, 0.65, 0.0),
                0.28,
                3,
            )
            .expect("composite capsule construction failed");
            Ok(FieldProgram::union(
                FieldProgram::union(sphere, rounded_box),
                capsule,
            ))
        }
        "hard-edge-box" => {
            FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.78, 0.62, 0.48), 0.0, 1)
        }
        "thin-cross" => {
            let horizontal =
                FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.82, 0.065, 0.42), 0.008, 1)
                    .expect("thin horizontal wall construction failed");
            let vertical =
                FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.065, 0.82, 0.42), 0.008, 2)
                    .expect("thin vertical wall construction failed");
            Ok(FieldProgram::union(horizontal, vertical))
        }
        "thin-strip" => {
            FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.82, 0.025, 0.42), 0.004, 2)
        }
        "thin-limit-slab" => {
            FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.78, 0.012, 0.40), 0.0, 1)
                .expect("near-sampling-limit slab construction failed")
                .transformed(Vec3::new(0.0, 0.003, 0.0), Vec3::ZERO, 1.0)
        }
        "thin-rod" => FieldProgram::capsule(
            Vec3::new(-0.72, 0.0, 0.0),
            Vec3::new(0.72, 0.0, 0.0),
            0.035,
            3,
        ),
        "narrow-bevel-box" => {
            FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.78, 0.62, 0.48), 0.025, 4)
        }
        "concave-notch" => {
            let body =
                FieldProgram::sphere(Vec3::ZERO, 1.0, 1).expect("concave body construction failed");
            let cutter = FieldProgram::capsule(
                Vec3::new(0.0, -0.28, 0.82),
                Vec3::new(0.0, 0.28, 0.82),
                0.32,
                2,
            )
            .expect("concavity cutter construction failed");
            Ok(FieldProgram::difference(body, cutter, 4))
        }
        "overlap-lobes" => {
            let left = FieldProgram::sphere(Vec3::new(-0.42, 0.0, 0.0), 0.72, 1)
                .expect("left overlap sphere construction failed");
            let right = FieldProgram::sphere(Vec3::new(0.42, 0.0, 0.0), 0.72, 2)
                .expect("right overlap sphere construction failed");
            Ok(FieldProgram::union(left, right))
        }
        "small-detail" => {
            let body = FieldProgram::sphere(Vec3::ZERO, 0.82, 1)
                .expect("small-detail body construction failed");
            let detail = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.82), 0.08, 4)
                .expect("small-detail feature construction failed");
            Ok(FieldProgram::union(body, detail))
        }
        "depth-scale" => {
            let near = FieldProgram::sphere(Vec3::ZERO, 0.72, 1)
                .expect("near depth object construction failed");
            let far = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.88), 0.24, 2)
                .expect("far depth object construction failed");
            Ok(FieldProgram::union(near, far))
        }
        "lighting-material" => {
            let left = FieldProgram::sphere(Vec3::new(-0.34, 0.0, 0.0), 0.68, 1)
                .expect("left lighting material construction failed");
            let right = FieldProgram::sphere(Vec3::new(0.34, 0.0, 0.0), 0.68, 2)
                .expect("right lighting material construction failed");
            let upper = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.34), 0.68, 3)
                .expect("upper lighting material construction failed");
            Ok(FieldProgram::union(FieldProgram::union(left, right), upper))
        }
        "independent-overlap-layers" => FieldProgram::sphere(Vec3::ZERO, 0.56, 1),
        "procedural-object-scene" => FieldProgram::sphere(Vec3::ZERO, 0.56, 1),
        "coplanar-depth-tie" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "translucent-single-layer" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "scale-sweep" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "closed-cavity-shell" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "enclosed-channel" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        _ => panic!("unknown analytic fixture: {shape}"),
    }
    .expect("benchmark field construction failed")
}

fn bounds(extent: f32) -> Aabb {
    Aabb::new(
        Vec3::new(-extent, -extent, -extent),
        Vec3::new(extent, extent, extent),
    )
    .expect("benchmark bounds are invalid")
}

fn percentile_nearest_rank(sorted: &[f64], percentile: usize) -> f64 {
    let rank = sorted.len().saturating_mul(percentile).div_ceil(100).max(1);
    sorted[rank - 1]
}

fn median(sorted: &[f64]) -> f64 {
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 0 {
        (sorted[middle - 1] + sorted[middle]) * 0.5
    } else {
        sorted[middle]
    }
}

/// Builds a deterministic, quasi-uniform reference point set by radial
/// bisection from the fixture origin. The fixtures are star-shaped about the
/// origin, so each direction has one outward surface crossing.
fn reference_surface_points(
    field: &FieldProgram,
    bounds_extent: f32,
    sample_count: usize,
) -> Vec<Vec3> {
    let origin_value = field
        .sample(Vec3::ZERO)
        .expect("reference origin query failed")
        .value;
    assert!(
        origin_value < 0.0,
        "reference ray origin must be inside the fixture"
    );

    let high_distance = bounds_extent * 3.0_f32.sqrt();
    let mut points = Vec::with_capacity(sample_count);
    for index in 0..sample_count {
        let fraction = (index as f32 + 0.5) / sample_count as f32;
        let y = 1.0 - 2.0 * fraction;
        let radial = (1.0 - y * y).max(0.0).sqrt();
        let angle = GOLDEN_ANGLE * index as f32;
        let direction = Vec3::new(radial * angle.cos(), y, radial * angle.sin());

        let mut low = 0.0_f32;
        let mut high = high_distance;
        let high_value = field
            .sample(direction * high)
            .expect("reference extent query failed")
            .value;
        assert!(
            high_value > 0.0,
            "reference extent does not enclose the fixture in every direction; increase --bounds-extent"
        );
        for _ in 0..32 {
            let middle = (low + high) * 0.5;
            let position = direction * middle;
            let value = field
                .sample(position)
                .expect("reference ray query failed")
                .value;
            if value < 0.0 {
                low = middle;
            } else {
                high = middle;
            }
        }
        points.push(direction * ((low + high) * 0.5));
    }
    points
}

#[derive(Clone, Copy, Debug)]
struct CoverageMetrics {
    mean_distance: f64,
    median_distance: f64,
    p95_distance: f64,
    maximum_distance: f64,
    within_target_error_fraction: f64,
    maximum_distance_over_target_error: f64,
}

/// Measures directed reference-surface-to-nearest-sample distance. This is a
/// deterministic coverage diagnostic, not a symmetric Hausdorff guarantee.
fn coverage_metrics(
    reference_points: &[Vec3],
    surfels: &[Surfel],
    target_error: f32,
) -> CoverageMetrics {
    assert!(!reference_points.is_empty());
    assert!(!surfels.is_empty());

    let mut distances: Vec<f64> = reference_points
        .iter()
        .map(|point| {
            surfels
                .iter()
                .map(|surfel| f64::from((surfel.position - *point).length()))
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    distances.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let within_target = distances
        .iter()
        .filter(|distance| **distance <= f64::from(target_error))
        .count();
    let mean_distance = distances.iter().sum::<f64>() / distances.len() as f64;
    let maximum_distance = distances[distances.len() - 1];

    CoverageMetrics {
        mean_distance,
        median_distance: median(&distances),
        p95_distance: percentile_nearest_rank(&distances, 95),
        maximum_distance,
        within_target_error_fraction: within_target as f64 / distances.len() as f64,
        maximum_distance_over_target_error: maximum_distance / f64::from(target_error),
    }
}

#[derive(Clone, Copy, Debug)]
struct TimingStats {
    mean_ms: f64,
    median_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

#[derive(Clone, Copy, Debug)]
struct RenderDifference {
    mean_absolute_byte_error: f64,
    max_byte_error: u8,
    different_bytes: usize,
    candidate_opaque_pixels: usize,
    intersection_pixels: usize,
    union_pixels: usize,
    mask_iou: f64,
    reference_recall: f64,
    candidate_precision: f64,
}

fn summarize_timings(timings: &[f64]) -> TimingStats {
    assert!(!timings.is_empty());
    let mut sorted = timings.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    TimingStats {
        mean_ms: sorted.iter().sum::<f64>() / sorted.len() as f64,
        median_ms: median(&sorted),
        p95_ms: percentile_nearest_rank(&sorted, 95),
        max_ms: *sorted.last().unwrap(),
    }
}

fn radical_inverse(mut index: u32, base: u32) -> f32 {
    let reciprocal_base = 1.0_f32 / base as f32;
    let mut factor = reciprocal_base;
    let mut value = 0.0_f32;
    while index > 0 {
        value += (index % base) as f32 * factor;
        index /= base;
        factor *= reciprocal_base;
    }
    value
}

/// Deterministic low-discrepancy points spanning the full query volume.
fn field_query_points(count: usize, extent: f32) -> Vec<Vec3> {
    assert!(count > 0 && count < u32::MAX as usize);
    assert!(extent.is_finite() && extent > 0.0);
    (0..count)
        .map(|index| {
            let index = index as u32 + 1;
            Vec3::new(
                (radical_inverse(index, 2) * 2.0 - 1.0) * extent,
                (radical_inverse(index, 3) * 2.0 - 1.0) * extent,
                (radical_inverse(index, 5) * 2.0 - 1.0) * extent,
            )
        })
        .collect()
}

fn composite_query_field() -> FieldProgram {
    let sphere = FieldProgram::sphere(Vec3::new(-0.38, 0.0, 0.0), 0.72, 11)
        .unwrap()
        .transformed(
            Vec3::new(-0.08, 0.03, 0.0),
            Vec3::new(0.1, -0.2, 0.15),
            0.92,
        )
        .unwrap();
    let rounded_box = FieldProgram::rounded_box(
        Vec3::new(0.38, 0.0, 0.0),
        Vec3::new(0.62, 0.56, 0.48),
        0.12,
        22,
    )
    .unwrap()
    .transformed(
        Vec3::new(0.04, -0.02, 0.08),
        Vec3::new(-0.1, 0.18, 0.24),
        1.08,
    )
    .unwrap();
    let capsule = FieldProgram::capsule(
        Vec3::new(0.0, -0.62, 0.0),
        Vec3::new(0.0, 0.62, 0.0),
        0.24,
        33,
    )
    .unwrap()
    .transformed(
        Vec3::new(0.0, 0.0, -0.12),
        Vec3::new(0.12, 0.0, -0.08),
        0.88,
    )
    .unwrap();
    let cutter = FieldProgram::sphere(Vec3::new(0.05, 0.0, 0.0), 0.34, 44)
        .unwrap()
        .transformed(Vec3::new(0.0, 0.06, 0.0), Vec3::new(0.0, 0.15, 0.0), 1.1)
        .unwrap();

    FieldProgram::difference(
        FieldProgram::union(FieldProgram::union(sphere, rounded_box), capsule),
        cutter,
        99,
    )
}

fn query_checksum(sample: crate::geometry::implicit::FieldSample) -> f64 {
    f64::from(sample.value)
        + f64::from(sample.material_id) * 0.0001
        + f64::from(sample.lipschitz_bound) * 0.01
}

fn timed_tree_queries(field: &FieldProgram, points: &[Vec3]) -> (f64, f64) {
    let started = Instant::now();
    let mut checksum = 0.0_f64;
    for point in points {
        let sample = std::hint::black_box(
            field
                .sample(std::hint::black_box(*point))
                .expect("tree field query failed"),
        );
        checksum += query_checksum(sample);
    }
    (
        std::hint::black_box(checksum),
        started.elapsed().as_secs_f64() * 1000.0,
    )
}

fn timed_flat_queries(
    field: &crate::geometry::implicit::FlatFieldProgram,
    workspace: &mut crate::geometry::implicit::FlatFieldWorkspace,
    points: &[Vec3],
) -> (f64, f64) {
    let started = Instant::now();
    let mut checksum = 0.0_f64;
    for point in points {
        let sample = std::hint::black_box(
            field
                .sample_with_workspace(std::hint::black_box(*point), workspace)
                .expect("flat field query failed"),
        );
        checksum += query_checksum(sample);
    }
    (
        std::hint::black_box(checksum),
        started.elapsed().as_secs_f64() * 1000.0,
    )
}

fn run_field_query_case(
    label: &str,
    field: &FieldProgram,
    points: &[Vec3],
    warmups: usize,
    measured: usize,
) -> String {
    assert!(!points.is_empty() && measured > 0);
    let compile_started = Instant::now();
    let flat = field.compile();
    let compile_ms = compile_started.elapsed().as_secs_f64() * 1000.0;
    let mut workspace = flat.create_workspace();

    for _ in 0..warmups {
        let (tree_checksum, _) = timed_tree_queries(field, points);
        let (flat_checksum, _) = timed_flat_queries(&flat, &mut workspace, points);
        assert!(
            (tree_checksum - flat_checksum).abs() <= 1.0e-5 * tree_checksum.abs().max(1.0),
            "tree and flat field query checksums differ during warmup"
        );
    }

    let mut tree_timings = Vec::with_capacity(measured);
    let mut flat_timings = Vec::with_capacity(measured);
    let mut tree_checksum = 0.0;
    let mut flat_checksum = 0.0;
    for run in 0..measured {
        if run % 2 == 0 {
            let (checksum, elapsed) = timed_tree_queries(field, points);
            tree_checksum = checksum;
            tree_timings.push(elapsed);
            let (checksum, elapsed) = timed_flat_queries(&flat, &mut workspace, points);
            flat_checksum = checksum;
            flat_timings.push(elapsed);
        } else {
            let (checksum, elapsed) = timed_flat_queries(&flat, &mut workspace, points);
            flat_checksum = checksum;
            flat_timings.push(elapsed);
            let (checksum, elapsed) = timed_tree_queries(field, points);
            tree_checksum = checksum;
            tree_timings.push(elapsed);
        }
    }

    let tree_stats = summarize_timings(&tree_timings);
    let flat_stats = summarize_timings(&flat_timings);
    let checksums_match =
        (tree_checksum - flat_checksum).abs() <= 1.0e-5 * tree_checksum.abs().max(1.0);
    let speedup = tree_stats.mean_ms / flat_stats.mean_ms;
    let queries_per_second = points.len() as f64 * 1000.0 / flat_stats.mean_ms;

    format!(
        r#"{{"fixture":{},"query_count":{},"warmup_runs":{},"measured_runs":{},"compile_ms":{:.6},"instruction_count":{},"instruction_record_bytes":64,"instruction_storage_bytes":{},"max_value_stack_depth":{},"max_transform_stack_depth":{},"tree_query_ms":{{"mean":{:.6},"median":{:.6},"p95":{:.6},"max":{:.6}}},"flat_query_ms":{{"mean":{:.6},"median":{:.6},"p95":{:.6},"max":{:.6}}},"flat_queries_per_second":{:.2},"flat_speedup_vs_tree":{:.6},"checksums_match":{}}}"#,
        json_string(label),
        points.len(),
        warmups,
        measured,
        compile_ms,
        flat.instruction_count(),
        flat.storage_bytes(),
        flat.max_value_stack_depth(),
        flat.max_transform_depth(),
        tree_stats.mean_ms,
        tree_stats.median_ms,
        tree_stats.p95_ms,
        tree_stats.max_ms,
        flat_stats.mean_ms,
        flat_stats.median_ms,
        flat_stats.p95_ms,
        flat_stats.max_ms,
        queries_per_second,
        speedup,
        checksums_match,
    )
}

fn run_field_query_comparison(
    shape: &str,
    primitive_field: &FieldProgram,
    extent: f32,
    query_count: usize,
    warmups: usize,
    measured: usize,
) -> String {
    let points = field_query_points(query_count, extent);
    let primitive = run_field_query_case(shape, primitive_field, &points, warmups, measured);
    let composite_field = composite_query_field();
    let composite = run_field_query_case(
        "composite-csg-transforms",
        &composite_field,
        &points,
        warmups,
        measured,
    );
    format!(
        r#"{{"query_distribution":"deterministic_low_discrepancy_volume","primitive":{},"composite":{}}}"#,
        primitive, composite,
    )
}

fn timed_scalar_field_queries(field: &FieldProgram, points: &[Vec3]) -> (f64, f64) {
    let started = Instant::now();
    let mut checksum = 0.0_f64;
    for point in points {
        let value = std::hint::black_box(
            field
                .sample(std::hint::black_box(*point))
                .expect("source field query failed")
                .value,
        );
        checksum += f64::from(value);
    }
    (
        std::hint::black_box(checksum),
        started.elapsed().as_secs_f64() * 1000.0,
    )
}

fn timed_sampled_grid_queries(grid: &SampledSdf, points: &[Vec3]) -> (f64, f64) {
    let started = Instant::now();
    let mut checksum = 0.0_f64;
    for point in points {
        let value = std::hint::black_box(
            grid.sample(std::hint::black_box(*point))
                .expect("query point fell outside sampled grid"),
        );
        checksum += f64::from(value);
    }
    (
        std::hint::black_box(checksum),
        started.elapsed().as_secs_f64() * 1000.0,
    )
}

fn run_sampled_sdf_case(
    label: &str,
    field: &FieldProgram,
    sample_bounds: Aabb,
    resolution: usize,
    points: &[Vec3],
    warmups: usize,
    measured: usize,
) -> String {
    assert!(resolution >= 2 && !points.is_empty() && measured > 0);

    let build_started = Instant::now();
    let grid = SampledSdf::build(field, sample_bounds, [resolution; 3])
        .expect("sampled-SDF grid construction failed");
    let build_ms = build_started.elapsed().as_secs_f64() * 1000.0;

    let mut absolute_errors = Vec::with_capacity(points.len());
    let mut squared_error_sum = 0.0_f64;
    for point in points {
        let reference = f64::from(
            field
                .sample(*point)
                .expect("source field query failed")
                .value,
        );
        let sampled = f64::from(
            grid.sample(*point)
                .expect("query point fell outside sampled grid"),
        );
        let error = (sampled - reference).abs();
        absolute_errors.push(error);
        squared_error_sum += error * error;
    }
    absolute_errors.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean_absolute_error = absolute_errors.iter().sum::<f64>() / absolute_errors.len() as f64;
    let rms_error = (squared_error_sum / absolute_errors.len() as f64).sqrt();
    let p95_absolute_error = percentile_nearest_rank(&absolute_errors, 95);
    let maximum_absolute_error = *absolute_errors.last().unwrap();

    for _ in 0..warmups {
        let _ = timed_scalar_field_queries(field, points);
        let _ = timed_sampled_grid_queries(&grid, points);
    }

    let mut source_timings = Vec::with_capacity(measured);
    let mut grid_timings = Vec::with_capacity(measured);
    let mut source_checksum = 0.0_f64;
    let mut grid_checksum = 0.0_f64;
    for run in 0..measured {
        if run % 2 == 0 {
            let (checksum, elapsed) = timed_scalar_field_queries(field, points);
            source_checksum = checksum;
            source_timings.push(elapsed);
            let (checksum, elapsed) = timed_sampled_grid_queries(&grid, points);
            grid_checksum = checksum;
            grid_timings.push(elapsed);
        } else {
            let (checksum, elapsed) = timed_sampled_grid_queries(&grid, points);
            grid_checksum = checksum;
            grid_timings.push(elapsed);
            let (checksum, elapsed) = timed_scalar_field_queries(field, points);
            source_checksum = checksum;
            source_timings.push(elapsed);
        }
    }

    let source_stats = summarize_timings(&source_timings);
    let grid_stats = summarize_timings(&grid_timings);
    let source_queries_per_second = points.len() as f64 * 1000.0 / source_stats.mean_ms;
    let grid_queries_per_second = points.len() as f64 * 1000.0 / grid_stats.mean_ms;
    let grid_speedup_vs_tree = source_stats.mean_ms / grid_stats.mean_ms;
    let checksum_delta = (source_checksum - grid_checksum).abs();

    format!(
        concat!(
            "{{",
            "\"fixture\":{},",
            "\"resolution\":[{},{},{}],",
            "\"grid_sample_count\":{},",
            "\"grid_storage_bytes\":{},",
            "\"grid_allocation_bytes\":{},",
            "\"grid_build_ms\":{:.6},",
            "\"query_count\":{},",
            "\"warmup_runs\":{},",
            "\"measured_runs\":{},",
            "\"source_tree_query_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"sampled_grid_query_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"source_tree_queries_per_second\":{:.2},",
            "\"sampled_grid_queries_per_second\":{:.2},",
            "\"sampled_grid_speedup_vs_tree\":{:.6},",
            "\"query_checksum_delta\":{:.10},",
            "\"interpolation_error\":{{\"mean_absolute\":{:.10},\"rms\":{:.10},\"p95_absolute\":{:.10},\"max_absolute\":{:.10}}}",
            "}}"
        ),
        json_string(label),
        resolution,
        resolution,
        resolution,
        grid.sample_count(),
        grid.storage_bytes(),
        grid.allocation_bytes(),
        build_ms,
        points.len(),
        warmups,
        measured,
        source_stats.mean_ms,
        source_stats.median_ms,
        source_stats.p95_ms,
        source_stats.max_ms,
        grid_stats.mean_ms,
        grid_stats.median_ms,
        grid_stats.p95_ms,
        grid_stats.max_ms,
        source_queries_per_second,
        grid_queries_per_second,
        grid_speedup_vs_tree,
        checksum_delta,
        mean_absolute_error,
        rms_error,
        p95_absolute_error,
        maximum_absolute_error,
    )
}

fn run_sampled_sdf_comparison(
    primitive_label: &str,
    primitive_field: &FieldProgram,
    extent: f32,
    resolutions: &[usize],
    query_count: usize,
    warmups: usize,
    measured: usize,
) -> String {
    let points = field_query_points(query_count, extent);
    let sample_bounds = bounds(extent);
    let composite_field = composite_query_field();
    let fixtures = [
        (primitive_label, primitive_field),
        ("composite-csg-transforms", &composite_field),
    ];
    let mut cases = Vec::with_capacity(fixtures.len() * resolutions.len());

    for (label, field) in fixtures {
        for resolution in resolutions {
            cases.push(run_sampled_sdf_case(
                label,
                field,
                sample_bounds,
                *resolution,
                &points,
                warmups,
                measured,
            ));
        }
    }

    format!(
        r#"{{"query_distribution":"deterministic_low_discrepancy_volume","query_count":{},"cases":[{}]}}"#,
        query_count,
        cases.join(","),
    )
}

fn updated_field(shape: &str, revision: usize) -> FieldProgram {
    let delta = revision as f32 * 0.01;
    match shape {
        "sphere" => FieldProgram::sphere(Vec3::ZERO, 1.0 + delta, 1),
        "rounded-box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.8 + delta, 0.65 + delta, 0.5 + delta),
            0.15,
            2,
        ),
        "capsule" => FieldProgram::capsule(
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
            0.4 + delta,
            3,
        ),
        _ => panic!("shape must be sphere, rounded-box, or capsule"),
    }
    .expect("updated field construction failed")
}

fn run_cache_update_comparison(
    shape: &str,
    initial_field: &FieldProgram,
    sample_bounds: Aabb,
    sampler: &AdaptiveSurfelSampler,
    measured: usize,
) -> String {
    assert!(measured > 0);
    let mut geometry = ProceduralGeometry::new(initial_field.clone());

    let initial_started = Instant::now();
    geometry
        .rebuild_surfels(sampler, sample_bounds)
        .expect("initial surfel cache build failed");
    let initial_build_ms = initial_started.elapsed().as_secs_f64() * 1000.0;
    let initial_count = geometry
        .cached_surfels(sampler, sample_bounds)
        .expect("initial cache should be fresh")
        .surfels
        .len();

    let mut invalidation_timings = Vec::with_capacity(measured);
    let mut rebuild_timings = Vec::with_capacity(measured);
    let mut final_count = initial_count;
    let mut final_revision = geometry.field_revision();

    for revision in 1..=measured {
        let next_field = updated_field(shape, revision);
        let invalidation_started = Instant::now();
        final_revision = geometry
            .replace_field(next_field)
            .expect("field revision overflow");
        invalidation_timings.push(invalidation_started.elapsed().as_secs_f64() * 1000.0);

        assert_eq!(
            geometry.cache_state(sampler, sample_bounds),
            SurfelCacheState::Stale,
            "field replacement must invalidate cached surfels"
        );
        assert!(
            geometry.cached_surfels(sampler, sample_bounds).is_none(),
            "stale geometry must not be served"
        );

        let rebuild_started = Instant::now();
        geometry
            .rebuild_surfels(sampler, sample_bounds)
            .expect("updated surfel cache rebuild failed");
        rebuild_timings.push(rebuild_started.elapsed().as_secs_f64() * 1000.0);
        final_count = geometry
            .cached_surfels(sampler, sample_bounds)
            .expect("rebuilt cache should be fresh")
            .surfels
            .len();
    }

    let invalidation_stats = summarize_timings(&invalidation_timings);
    let rebuild_stats = summarize_timings(&rebuild_timings);
    let cache_allocation_bytes = final_count * size_of::<Surfel>();

    format!(
        concat!(
            "{{",
            "\"fixture\":{},",
            "\"initial_revision\":0,",
            "\"final_revision\":{},",
            "\"initial_surfel_count\":{},",
            "\"final_surfel_count\":{},",
            "\"initial_build_ms\":{:.6},",
            "\"invalidation_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"rebuild_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"final_surfel_payload_bytes\":{},",
            "\"cache_state_fresh_after_rebuild\":{}",
            "}}"
        ),
        json_string(shape),
        final_revision,
        initial_count,
        final_count,
        initial_build_ms,
        invalidation_stats.mean_ms,
        invalidation_stats.median_ms,
        invalidation_stats.p95_ms,
        invalidation_stats.max_ms,
        rebuild_stats.mean_ms,
        rebuild_stats.median_ms,
        rebuild_stats.p95_ms,
        rebuild_stats.max_ms,
        cache_allocation_bytes,
        geometry.cache_state(sampler, sample_bounds) == SurfelCacheState::Fresh,
    )
}

fn reference_pixels(points: &[Vec3], pixels_per_world_unit: f32) -> Vec<Pixel> {
    let reference_size = 0.99 / pixels_per_world_unit;
    points
        .iter()
        .map(|point| Pixel {
            id: 7,
            x: point.x,
            y: point.y,
            z: point.z,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            size_factor: reference_size,
        })
        .collect()
}

fn scale_pixel_footprints(pixels: &[Pixel], scale: f32) -> Vec<Pixel> {
    assert!(
        scale.is_finite() && scale > 0.0,
        "footprint scale must be finite and positive"
    );
    let mut scaled = pixels.to_vec();
    for pixel in &mut scaled {
        pixel.size_factor *= scale;
        assert!(
            pixel.size_factor.is_finite() && pixel.size_factor > 0.0,
            "scaled pixel footprint must remain finite and positive"
        );
    }
    scaled
}

fn render_with_timings(
    pixels: &[Pixel],
    view: &ViewState,
    light: &Light,
    width: u32,
    height: u32,
    warmups: usize,
    measured: usize,
) -> (Vec<u8>, TimingStats) {
    for _ in 0..warmups {
        let _ = render_cpu_frame(pixels, view, light, width, height);
    }

    let mut timings = Vec::with_capacity(measured);
    let mut frame = Vec::new();
    for _ in 0..measured {
        let started = Instant::now();
        frame = render_cpu_frame(pixels, view, light, width, height);
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    (frame, summarize_timings(&timings))
}

fn compare_rendered_frames(reference: &[u8], candidate: &[u8]) -> Option<RenderDifference> {
    if reference.is_empty() || reference.len() != candidate.len() || reference.len() % 4 != 0 {
        return None;
    }

    let mut absolute_sum = 0u64;
    let mut max_byte_error = 0u8;
    let mut different_bytes = 0usize;
    let mut reference_opaque_pixels = 0usize;
    let mut candidate_opaque_pixels = 0usize;
    let mut intersection_pixels = 0usize;
    let mut union_pixels = 0usize;

    for (reference_pixel, candidate_pixel) in
        reference.chunks_exact(4).zip(candidate.chunks_exact(4))
    {
        let reference_opaque = reference_pixel[0] != 0;
        let candidate_opaque = candidate_pixel[0] != 0;
        if reference_opaque {
            reference_opaque_pixels += 1;
        }
        if candidate_opaque {
            candidate_opaque_pixels += 1;
        }
        if reference_opaque && candidate_opaque {
            intersection_pixels += 1;
        }
        if reference_opaque || candidate_opaque {
            union_pixels += 1;
        }

        for (&reference_byte, &candidate_byte) in reference_pixel.iter().zip(candidate_pixel.iter())
        {
            let delta = reference_byte.abs_diff(candidate_byte);
            absolute_sum += u64::from(delta);
            max_byte_error = max_byte_error.max(delta);
            if delta != 0 {
                different_bytes += 1;
            }
        }
    }

    let mask_iou = if union_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / union_pixels as f64
    };
    let reference_recall = if reference_opaque_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / reference_opaque_pixels as f64
    };
    let candidate_precision = if candidate_opaque_pixels == 0 {
        1.0
    } else {
        intersection_pixels as f64 / candidate_opaque_pixels as f64
    };

    Some(RenderDifference {
        mean_absolute_byte_error: absolute_sum as f64 / reference.len() as f64,
        max_byte_error,
        different_bytes,
        candidate_opaque_pixels,
        intersection_pixels,
        union_pixels,
        mask_iou,
        reference_recall,
        candidate_precision,
    })
}

fn save_rgba_png(path: &PathBuf, width: u32, height: u32, bytes: &[u8]) {
    let image = image::RgbaImage::from_raw(width, height, bytes.to_vec())
        .expect("rendered frame dimensions do not match RGBA byte count");
    image
        .save(path)
        .expect("could not save render comparison image");
}

fn difference_visualization(reference: &[u8], candidate: &[u8]) -> Vec<u8> {
    assert_eq!(reference.len(), candidate.len());
    assert_eq!(reference.len() % 4, 0);

    let mut output = Vec::with_capacity(reference.len());
    for (reference_pixel, candidate_pixel) in
        reference.chunks_exact(4).zip(candidate.chunks_exact(4))
    {
        let reference_opaque = reference_pixel[0] != 0;
        let candidate_opaque = candidate_pixel[0] != 0;
        let color = if reference_pixel == candidate_pixel {
            [0, 0, 0, 255]
        } else if reference_opaque && !candidate_opaque {
            [255, 0, 0, 255]
        } else if !reference_opaque && candidate_opaque {
            [0, 0, 255, 255]
        } else {
            [255, 255, 0, 255]
        };
        output.extend_from_slice(&color);
    }
    output
}

fn json_string(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{}\"", escaped)
}

fn run_render_comparison(
    shape: &str,
    field: &FieldProgram,
    result: &SamplingResult,
    bounds_extent: f32,
    width: u32,
    height: u32,
    pixels_per_world_unit: f32,
    reference_sample_count: usize,
    warmups: usize,
    measured: usize,
    footprint_scales: &[f32],
    output_directory: &str,
) -> String {
    let reference_points = reference_surface_points(field, bounds_extent, reference_sample_count);
    let reference = reference_pixels(&reference_points, pixels_per_world_unit);
    let candidate_base = result
        .to_pixels_with_footprint_scale(1, 1.0, |_| [1.0, 1.0, 1.0, 1.0])
        .expect("the benchmark baseline footprint scale is valid");
    assert!(
        !footprint_scales.is_empty(),
        "at least one footprint scale is required"
    );

    // This exactly matches the current CPU renderer's constant projection scale.
    let camera_z = 20.0;
    let view = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 0.0,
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
        scale: pixels_per_world_unit * camera_z,
    };
    let light = Light {
        x: 0.0,
        y: 0.0,
        z: camera_z,
        intensity: 1000.0,
    };

    let (reference_frame, reference_timing) =
        render_with_timings(&reference, &view, &light, width, height, warmups, measured);

    let output = PathBuf::from(output_directory);
    fs::create_dir_all(&output).expect("could not create render comparison directory");
    let reference_path = output.join(format!("{shape}-reference.png"));
    save_rgba_png(&reference_path, width, height, &reference_frame);
    let reference_opaque_pixels = reference_frame
        .chunks_exact(4)
        .filter(|pixel| pixel[0] != 0)
        .count();

    let oriented_surfel_qualification = run_oriented_surfel_qualification(
        shape,
        field,
        result,
        &reference_points,
        width,
        height,
        pixels_per_world_unit,
        warmups,
        measured,
        &output,
    );

    let mut sweep_entries = Vec::with_capacity(footprint_scales.len());
    for &footprint_scale in footprint_scales {
        let candidate = scale_pixel_footprints(&candidate_base, footprint_scale);
        let (candidate_frame, candidate_timing) =
            render_with_timings(&candidate, &view, &light, width, height, warmups, measured);
        let difference = compare_rendered_frames(&reference_frame, &candidate_frame)
            .expect("rendered reference and candidate frames must have equal RGBA sizes");

        let scale_tag =
            format!("{:.3}_{:08x}", footprint_scale, footprint_scale.to_bits()).replace('.', "_");
        let candidate_path = output.join(format!("{shape}-surfel-scale-{scale_tag}.png"));
        let difference_path = output.join(format!("{shape}-difference-scale-{scale_tag}.png"));
        save_rgba_png(
            &candidate_path,
            width,
            height,
            &cpu_bytes_to_rgba(&candidate_frame),
        );
        let diff_image = difference_visualization(&reference_frame, &candidate_frame);
        save_rgba_png(&difference_path, width, height, &diff_image);

        sweep_entries.push(format!(
            concat!(
                "{{",
                "\"footprint_scale\":{:.6},",
                "\"surfel_render_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"surfel_opaque_pixels\":{},",
                "\"intersection_pixels\":{},",
                "\"union_pixels\":{},",
                "\"mask_iou\":{:.8},",
                "\"reference_recall\":{:.8},",
                "\"surfel_precision\":{:.8},",
                "\"mean_absolute_byte_error\":{:.8},",
                "\"max_byte_error\":{},",
                "\"different_bytes\":{},",
                "\"surfel_png\":{},",
                "\"difference_png\":{}",
                "}}"
            ),
            footprint_scale,
            candidate_timing.mean_ms,
            candidate_timing.median_ms,
            candidate_timing.p95_ms,
            candidate_timing.max_ms,
            difference.candidate_opaque_pixels,
            difference.intersection_pixels,
            difference.union_pixels,
            difference.mask_iou,
            difference.reference_recall,
            difference.candidate_precision,
            difference.mean_absolute_byte_error,
            difference.max_byte_error,
            difference.different_bytes,
            json_string(&candidate_path.to_string_lossy()),
            json_string(&difference_path.to_string_lossy()),
        ));
    }

    format!(
        concat!(
            "{{",
            "\"width\":{},",
            "\"height\":{},",
            "\"pixels_per_world_unit\":{:.6},",
            "\"reference_surface_samples\":{},",
            "\"reference_render_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"reference_opaque_pixels\":{},",
            "\"footprint_sweep\":[{}],",
            "\"oriented_surfel_qualification\":{},",
            "\"reference_png\":{}",
            "}}"
        ),
        width,
        height,
        pixels_per_world_unit,
        reference_sample_count,
        reference_timing.mean_ms,
        reference_timing.median_ms,
        reference_timing.p95_ms,
        reference_timing.max_ms,
        reference_opaque_pixels,
        sweep_entries.join(","),
        oriented_surfel_qualification,
        json_string(&reference_path.to_string_lossy()),
    )
}

fn render_surfel_with_timings(
    surfels: &[RenderSurfel],
    view: &ViewState,
    light: &Light,
    width: u32,
    height: u32,
    warmups: usize,
    measured: usize,
    normal_lighting: bool,
) -> (Vec<u8>, TimingStats, f64, usize) {
    let preparation_started = Instant::now();
    let mut renderer = SurfelFrameRenderer::new(surfels, width, height, normal_lighting);
    let preparation_ms = preparation_started.elapsed().as_secs_f64() * 1000.0;
    let prepared_count = renderer.surfel_count();

    for _ in 0..warmups {
        let _ = renderer.render(view, light);
    }

    let mut timings = Vec::with_capacity(measured);
    for _ in 0..measured {
        let started = Instant::now();
        let _ = renderer.render(view, light);
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let frame = renderer.render(view, light).to_vec();
    (
        frame,
        summarize_timings(&timings),
        preparation_ms,
        prepared_count,
    )
}

#[derive(Clone, Copy, Debug)]
struct NormalErrorMetrics {
    compared: usize,
    mean_degrees: f64,
    median_degrees: f64,
    p95_degrees: f64,
    maximum_degrees: f64,
}

fn analytic_sphere_normal(center: Vec3, position: Vec3) -> Option<Vec3> {
    (position - center).normalized()
}

fn analytic_rounded_box_normal(center: Vec3, half_extents: Vec3, position: Vec3) -> Option<Vec3> {
    let local = position - center;
    let q = local.abs() - half_extents;
    let outside = q.max(Vec3::ZERO);
    let outside_length = outside.length();
    if outside_length > 1.0e-7 {
        return Vec3::new(
            local.x.signum() * outside.x / outside_length,
            local.y.signum() * outside.y / outside_length,
            local.z.signum() * outside.z / outside_length,
        )
        .normalized();
    }

    // Interior points use the active max(q) face derivative. The selected
    // fixture's rounded surface is outside the core box, but keep the
    // face fallback explicit for degenerate/zero-radius test cases.
    let axis = if q.x >= q.y && q.x >= q.z {
        Vec3::new(local.x.signum(), 0.0, 0.0)
    } else if q.y >= q.z {
        Vec3::new(0.0, local.y.signum(), 0.0)
    } else {
        Vec3::new(0.0, 0.0, local.z.signum())
    };
    axis.normalized()
}

fn analytic_capsule_normal(a: Vec3, b: Vec3, position: Vec3) -> Option<Vec3> {
    let axis = b - a;
    let denominator = axis.dot(axis);
    let t = if denominator > f32::EPSILON {
        ((position - a).dot(axis) / denominator).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (position - (a + axis * t)).normalized()
}

/// Independent fixture gradient. The sampler uses FieldProgram::normal's
/// finite differences; this reference uses closed-form primitive gradients.
/// For the composite union, the sampled material identifies the active leaf.
fn analytic_fixture_normal(shape: &str, position: Vec3, material_id: u32) -> Option<Vec3> {
    match (shape, material_id) {
        ("sphere", _) => analytic_sphere_normal(Vec3::ZERO, position),
        ("rounded-box", _) => {
            analytic_rounded_box_normal(Vec3::ZERO, Vec3::new(0.8, 0.65, 0.5), position)
        }
        ("capsule", _) => analytic_capsule_normal(
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
            position,
        ),
        ("composite", 1) => analytic_sphere_normal(Vec3::new(-0.25, 0.0, 0.0), position),
        ("composite", 2) => analytic_rounded_box_normal(
            Vec3::new(0.30, 0.0, 0.0),
            Vec3::new(0.65, 0.60, 0.55),
            position,
        ),
        ("composite", 3) => analytic_capsule_normal(
            Vec3::new(0.0, -0.65, 0.0),
            Vec3::new(0.0, 0.65, 0.0),
            position,
        ),
        _ => None,
    }
}

fn normal_error_metrics(
    shape: &str,
    field: &FieldProgram,
    surfels: &[Surfel],
) -> NormalErrorMetrics {
    let mut errors = Vec::with_capacity(surfels.len());
    for surfel in surfels {
        let material_id = field
            .sample(surfel.position)
            .expect("field material query failed")
            .material_id;
        if let Some(reference) = analytic_fixture_normal(shape, surfel.position, material_id) {
            let dot = surfel.normal.dot(reference).clamp(-1.0, 1.0);
            errors.push(f64::from(dot.acos().to_degrees()));
        }
    }
    assert!(
        !errors.is_empty(),
        "fixture produced no comparable analytic normals"
    );
    errors.sort_by(|a, b| a.partial_cmp(b).unwrap());
    NormalErrorMetrics {
        compared: errors.len(),
        mean_degrees: errors.iter().sum::<f64>() / errors.len() as f64,
        median_degrees: median(&errors),
        p95_degrees: percentile_nearest_rank(&errors, 95),
        maximum_degrees: *errors.last().unwrap(),
    }
}

fn reference_render_surfels(
    shape: &str,
    field: &FieldProgram,
    points: &[Vec3],
    pixels_per_world_unit: f32,
) -> Vec<RenderSurfel> {
    points
        .iter()
        .map(|point| {
            let sample = field.sample(*point).expect("reference field sample failed");
            let normal = analytic_fixture_normal(shape, *point, sample.material_id)
                .expect("analytic fixture reference normal is undefined");
            let color = crate::geometry::demo::material_color(sample.material_id);
            RenderSurfel {
                position: SurfelVec3::new(point.x, point.y, point.z),
                normal: SurfelVec3::new(normal.x, normal.y, normal.z),
                radius: 0.80 / pixels_per_world_unit,
                color,
            }
        })
        .collect()
}

fn sampled_render_surfels(result: &SamplingResult) -> Vec<RenderSurfel> {
    result
        .surfels
        .iter()
        .map(|surfel| RenderSurfel {
            position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
            normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
            radius: surfel.radius,
            color: crate::geometry::demo::material_color(surfel.material_id),
        })
        .collect()
}

fn independent_overlap_layer_surfels() -> Vec<RenderSurfel> {
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.15))
        .expect("independent-layer sampler configuration failed");
    let layers = [
        (Vec3::ZERO, 0.56, 1),
        (Vec3::new(0.28, 0.0, 0.42), 0.56, 2),
        (Vec3::new(-0.28, 0.0, 0.32), 0.48, 3),
    ];
    let mut surfels = Vec::new();
    for (center, radius, material_id) in layers {
        let field = FieldProgram::sphere(center, radius, material_id)
            .expect("independent overlap layer construction failed");
        let sampled = sampler
            .sample(&field, bounds(1.5))
            .expect("independent overlap layer sampling failed");
        surfels.extend(sampled_render_surfels(&sampled));
    }
    surfels
}

/// Samples separate production geometry objects through their independent
/// revisioned caches, then flattens them in scene insertion order for rendering.
fn procedural_object_scene_surfels() -> Vec<RenderSurfel> {
    let sphere = FieldProgram::sphere(Vec3::ZERO, 0.52, 1)
        .expect("production scene sphere construction failed");
    let rounded_box = FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.48, 0.37, 0.34), 0.09, 2)
        .expect("production scene box construction failed");
    let capsule = FieldProgram::capsule(
        Vec3::new(-0.34, 0.0, 0.0),
        Vec3::new(0.34, 0.0, 0.0),
        0.21,
        3,
    )
    .expect("production scene capsule construction failed");

    // A transformed parent owns two independently cached geometry children.
    let mut group = SceneNode::new(SceneTransform::new(
        Vec3::new(0.10, 0.08, 0.0),
        Vec3::new(0.0, 0.14, 0.0),
        1.0,
    ));
    group.add_child(SceneNode::with_geometry(
        ProceduralGeometry::new(sphere),
        SceneTransform::new(Vec3::new(-0.42, 0.0, 0.0), Vec3::new(0.0, 0.12, 0.0), 1.0),
    ));
    group.add_child(SceneNode::with_geometry(
        ProceduralGeometry::new(rounded_box),
        SceneTransform::new(
            Vec3::new(0.36, 0.02, 0.08),
            Vec3::new(0.12, 0.28, 0.06),
            0.9,
        ),
    ));

    let mut scene = ProceduralScene::new();
    scene.add_root(group);
    scene.add_object(ProceduralGeometry::new(
        capsule
            .transformed(
                Vec3::new(0.05, -0.28, 0.32),
                Vec3::new(0.2, 0.0, 0.31),
                0.92,
            )
            .expect("production scene capsule transform failed"),
    ));

    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.15))
        .expect("production scene sampler configuration failed");
    let scene_bounds = bounds(1.5);
    scene
        .rebuild_surfels(&sampler, scene_bounds)
        .expect("production scene object cache build failed");
    let sampled = scene
        .cached_surfels(&sampler, scene_bounds)
        .expect("production scene returned stale or incomplete object caches");

    sampled
        .iter()
        .map(|surfel| RenderSurfel {
            position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
            normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
            radius: surfel.radius,
            color: crate::geometry::demo::material_color(surfel.material_id),
        })
        .collect()
}

fn closed_cavity_field() -> FieldProgram {
    let outer = FieldProgram::sphere(Vec3::ZERO, 0.64, 1)
        .expect("closed cavity outer sphere construction failed");
    let inner = FieldProgram::sphere(Vec3::ZERO, 0.24, 2)
        .expect("closed cavity inner sphere construction failed");
    FieldProgram::difference(outer, inner, 2)
}

fn closed_cavity_surfels() -> Vec<RenderSurfel> {
    let field = closed_cavity_field();
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.055))
        .expect("closed cavity sampler configuration failed");
    let sampled = sampler
        .sample(&field, bounds(1.5))
        .expect("closed cavity sampling failed");
    sampled_render_surfels(&sampled)
}

fn enclosed_channel_field() -> FieldProgram {
    let outer = FieldProgram::sphere(Vec3::ZERO, 0.72, 1)
        .expect("enclosed channel outer sphere construction failed");
    let channel = FieldProgram::capsule(
        Vec3::new(-0.28, 0.33, 0.0),
        Vec3::new(0.28, 0.33, 0.0),
        0.09,
        2,
    )
    .expect("enclosed channel capsule construction failed");
    FieldProgram::difference(outer, channel, 2)
}

fn enclosed_channel_surfels() -> Vec<RenderSurfel> {
    let field = enclosed_channel_field();
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.045))
        .expect("enclosed channel sampler configuration failed");
    let sampled = sampler
        .sample(&field, bounds(1.5))
        .expect("enclosed channel sampling failed");
    sampled_render_surfels(&sampled)
}

fn scale_sweep_surfels() -> Vec<RenderSurfel> {
    let levels = [
        (-0.90, 0.84, 1),
        (-0.30, 0.56, 2),
        (0.30, 0.36, 3),
        (0.90, 0.20, 4),
    ];
    let mut group = SceneNode::new(SceneTransform::IDENTITY);
    for (center_x, uniform_scale, material_id) in levels {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.5, material_id)
            .expect("scale sweep sphere construction failed");
        group.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(field),
            SceneTransform::new(Vec3::new(center_x, 0.0, 0.0), Vec3::ZERO, uniform_scale),
        ));
    }

    let mut scene = ProceduralScene::new();
    scene.add_root(group);
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.045))
        .expect("scale sweep sampler configuration failed");
    scene
        .rebuild_surfels(&sampler, bounds(1.5))
        .expect("scale sweep scene sampling failed");
    scene
        .cached_surfels(&sampler, bounds(1.5))
        .expect("scale sweep scene caches were stale")
        .iter()
        .map(|surfel| RenderSurfel {
            position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
            normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
            radius: surfel.radius,
            color: crate::geometry::demo::material_color(surfel.material_id),
        })
        .collect()
}

/// Three identical footprints with distinct colors make the depth tie rule visible.
fn coplanar_depth_tie_surfels() -> Vec<RenderSurfel> {
    [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
    ]
    .iter()
    .map(|color| RenderSurfel {
        position: SurfelVec3::new(0.0, 0.0, 0.0),
        normal: SurfelVec3::new(0.0, 0.0, 1.0),
        radius: 0.52,
        color: *color,
    })
    .collect()
}

/// A glass-like foreground sample, a farther transparent layer, an opaque
/// background, a transparent fragment behind it, and a fully transparent sample.
fn translucent_material_surfels() -> Vec<RenderSurfel> {
    [
        (0.0, 0.0, -0.25, [0.0, 0.0, 1.0, 1.0]),
        (0.0, 0.0, 0.25, [1.0, 0.0, 0.0, 0.5]),
        (0.0, 0.0, 0.10, [0.0, 1.0, 0.0, 0.75]),
        (0.0, 0.0, -0.45, [1.0, 1.0, 0.0, 0.6]),
        (0.0, 0.0, 0.42, [1.0, 1.0, 1.0, 0.0]),
    ]
    .iter()
    .map(|(x, y, z, color)| RenderSurfel {
        position: SurfelVec3::new(*x, *y, *z),
        normal: SurfelVec3::new(0.0, 0.0, 1.0),
        radius: 0.62,
        color: *color,
    })
    .collect()
}

fn cpu_bytes_to_rgba(bytes: &[u8]) -> Vec<u8> {
    assert_eq!(bytes.len() % 4, 0);
    let mut rgba = Vec::with_capacity(bytes.len());
    for pixel in bytes.chunks_exact(4) {
        // CPU and surfel renderers both emit SDL RGBA8888 bytes as A,B,G,R
        // on little-endian targets. Convert those bytes to canonical PNG RGBA.
        rgba.extend_from_slice(&[pixel[3], pixel[2], pixel[1], pixel[0]]);
    }
    rgba
}

fn cpu_bytes_to_surfel_order(bytes: &[u8]) -> Vec<u8> {
    // Both production renderers write the same SDL RGBA8888 byte order:
    // alpha, blue, green, red. Preserve bytes for apples-to-apples comparison.
    assert_eq!(bytes.len() % 4, 0);
    bytes.to_vec()
}

fn surfel_bytes_to_rgba(bytes: &[u8]) -> Vec<u8> {
    assert_eq!(bytes.len() % 4, 0);
    let mut rgba = Vec::with_capacity(bytes.len());
    for pixel in bytes.chunks_exact(4) {
        // The SDL RGBA8888 texture is stored as A,B,G,R bytes on little-endian
        // targets. Convert to canonical R,G,B,A for PNG artifacts.
        rgba.extend_from_slice(&[pixel[3], pixel[2], pixel[1], pixel[0]]);
    }
    rgba
}

fn mean_shading_byte_error(reference: &[u8], candidate: &[u8]) -> f64 {
    assert_eq!(reference.len(), candidate.len());
    assert_eq!(reference.len() % 4, 0);
    let mut error_sum = 0u64;
    let mut channel_count = 0usize;
    for (reference_pixel, candidate_pixel) in
        reference.chunks_exact(4).zip(candidate.chunks_exact(4))
    {
        if reference_pixel[0] == 0 || candidate_pixel[0] == 0 {
            continue;
        }
        for channel in 1..4 {
            error_sum += u64::from(reference_pixel[channel].abs_diff(candidate_pixel[channel]));
            channel_count += 1;
        }
    }
    if channel_count == 0 {
        0.0
    } else {
        error_sum as f64 / channel_count as f64
    }
}

#[derive(Clone, Copy, Debug)]
struct ContourMetrics {
    mean_pixels: f64,
    p95_pixels: f64,
    maximum_pixels: f64,
}

fn contour_points(frame: &[u8], width: u32, height: u32) -> Vec<(i32, i32)> {
    assert_eq!(frame.len(), width as usize * height as usize * 4);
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
            let mut boundary = false;
            for (dx, dy) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                if !opaque(x + dx, y + dy) {
                    boundary = true;
                    break;
                }
            }
            if boundary {
                points.push((x, y));
            }
        }
    }
    points
}

fn symmetric_contour_distance(
    reference: &[u8],
    candidate: &[u8],
    width: u32,
    height: u32,
) -> Option<ContourMetrics> {
    if reference.len() != candidate.len() || reference.len() != width as usize * height as usize * 4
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
    Some(ContourMetrics {
        mean_pixels: distances.iter().sum::<f64>() / distances.len() as f64,
        p95_pixels: percentile_nearest_rank(&distances, 95),
        maximum_pixels: *distances.last().unwrap(),
    })
}

fn qualification_view(angles: (f32, f32, f32), pixels_per_world_unit: f32) -> ViewState {
    let camera_z = 20.0;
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
        scale: pixels_per_world_unit * camera_z,
    }
}

fn run_oriented_surfel_qualification(
    shape: &str,
    field: &FieldProgram,
    result: &SamplingResult,
    reference_points: &[Vec3],
    width: u32,
    height: u32,
    pixels_per_world_unit: f32,
    warmups: usize,
    measured: usize,
    output_directory: &PathBuf,
) -> String {
    let normal_error = normal_error_metrics(shape, field, &result.surfels);
    let candidate_surfels = sampled_render_surfels(result);
    let reference_surfels =
        reference_render_surfels(shape, field, reference_points, pixels_per_world_unit);
    let legacy_pixels = result.to_pixels(1, crate::geometry::demo::material_color);
    let views = [
        ("front-key", (0.0, 0.0, 0.0), (2.5, 1.8, 3.2)),
        ("three-quarter-key", (0.35, 0.62, 0.12), (2.5, 1.8, 3.2)),
        ("grazing-key", (1.28, 0.18, 0.0), (2.5, 1.8, 3.2)),
        ("rotated-key", (-0.58, 0.92, 0.24), (2.5, 1.8, 3.2)),
        ("front-side", (0.0, 0.0, 0.0), (-2.5, 1.0, 2.0)),
        ("three-quarter-side", (0.35, 0.62, 0.12), (-2.5, 1.0, 2.0)),
        ("grazing-side", (1.28, 0.18, 0.0), (-2.5, 1.0, 2.0)),
        ("rotated-side", (-0.58, 0.92, 0.24), (-2.5, 1.0, 2.0)),
    ];
    let mut entries = Vec::with_capacity(views.len());

    for (view_name, angles, light_position) in views {
        let view = qualification_view(angles, pixels_per_world_unit);
        let light = Light {
            x: light_position.0,
            y: light_position.1,
            z: light_position.2,
            intensity: 3.5,
        };
        let mut reference_renderer =
            SurfelFrameRenderer::new(&reference_surfels, width, height, true);
        let reference_frame = reference_renderer.render(&view, &light).to_vec();

        let (candidate_frame, candidate_timing, preparation_ms, prepared_count) =
            render_surfel_with_timings(
                &candidate_surfels,
                &view,
                &light,
                width,
                height,
                warmups,
                measured,
                true,
            );
        let (legacy_frame, legacy_timing) = render_with_timings(
            &legacy_pixels,
            &view,
            &light,
            width,
            height,
            warmups,
            measured,
        );

        let difference = compare_rendered_frames(&reference_frame, &candidate_frame)
            .expect("analytic reference and candidate frame sizes must match");
        let contour_error =
            symmetric_contour_distance(&reference_frame, &candidate_frame, width, height)
                .expect("both reference and candidate must have non-empty contours");
        let shading_error = mean_shading_byte_error(&reference_frame, &candidate_frame);
        let false_hole_fraction = 1.0 - difference.reference_recall;

        // Compare the legacy Pixel output to the exact same analytic reference.
        // Both production CPU paths use the same A,B,G,R SDL texture byte order.
        let legacy_comparison_frame = cpu_bytes_to_surfel_order(&legacy_frame);
        let legacy_difference = compare_rendered_frames(&reference_frame, &legacy_comparison_frame)
            .expect("analytic reference and legacy frame sizes must match");
        let legacy_contour_error =
            symmetric_contour_distance(&reference_frame, &legacy_comparison_frame, width, height)
                .expect("both reference and legacy renderer must have non-empty contours");
        let legacy_shading_error =
            mean_shading_byte_error(&reference_frame, &legacy_comparison_frame);
        let legacy_false_hole_fraction = 1.0 - legacy_difference.reference_recall;

        let reference_path =
            output_directory.join(format!("{shape}-{view_name}-analytic-reference.png"));
        let candidate_path =
            output_directory.join(format!("{shape}-{view_name}-oriented-surfel.png"));
        let legacy_path = output_directory.join(format!("{shape}-{view_name}-legacy-pixel.png"));
        let difference_path = output_directory.join(format!("{shape}-{view_name}-difference.png"));
        let legacy_difference_path =
            output_directory.join(format!("{shape}-{view_name}-legacy-difference.png"));
        save_rgba_png(
            &reference_path,
            width,
            height,
            &surfel_bytes_to_rgba(&reference_frame),
        );
        save_rgba_png(
            &candidate_path,
            width,
            height,
            &surfel_bytes_to_rgba(&candidate_frame),
        );
        save_rgba_png(
            &legacy_path,
            width,
            height,
            &cpu_bytes_to_rgba(&legacy_frame),
        );
        save_rgba_png(
            &difference_path,
            width,
            height,
            &difference_visualization(&reference_frame, &candidate_frame),
        );
        save_rgba_png(
            &legacy_difference_path,
            width,
            height,
            &difference_visualization(&reference_frame, &legacy_comparison_frame),
        );

        let speed_ratio = if candidate_timing.mean_ms > 0.0 {
            legacy_timing.mean_ms / candidate_timing.mean_ms
        } else {
            0.0
        };
        let reference_opaque = reference_frame
            .chunks_exact(4)
            .filter(|pixel| pixel[0] != 0)
            .count();
        entries.push(format!(
            concat!(
                "{{",
                "\"view\":{},",
                "\"object_rotation_radians\":[{:.6},{:.6},{:.6}],",
                "\"light_position\":[{:.6},{:.6},{:.6}],",
                "\"light_intensity\":3.5,",
                "\"reference_surfels\":{},",
                "\"candidate_surfels\":{},",
                "\"prepared_candidate_surfels\":{},",
                "\"reference_opaque_pixels\":{},",
                "\"candidate_opaque_pixels\":{},",
                "\"mask_iou\":{:.8},",
                "\"reference_recall\":{:.8},",
                "\"candidate_precision\":{:.8},",
                "\"false_hole_fraction_inside_reference\":{:.8},",
                "\"symmetric_contour_distance_pixels\":{{\"mean\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"mean_shading_byte_error_on_overlap\":{:.8},",
                "\"legacy_mask_iou\":{:.8},",
                "\"legacy_reference_recall\":{:.8},",
                "\"legacy_precision\":{:.8},",
                "\"legacy_false_hole_fraction_inside_reference\":{:.8},",
                "\"legacy_symmetric_contour_distance_pixels\":{{\"mean\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"legacy_mean_shading_byte_error_on_overlap\":{:.8},",
                "\"candidate_preparation_ms\":{:.6},",
                "\"legacy_cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"oriented_surfel_cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"legacy_over_surfel_mean_frame_time_ratio\":{:.6},",
                "\"reference_png\":{},",
                "\"candidate_png\":{},",
                "\"legacy_png\":{},",
                "\"difference_png\":{},",
                "\"legacy_difference_png\":{}",
                "}}"
            ),
            json_string(view_name),
            angles.0, angles.1, angles.2,
            light_position.0, light_position.1, light_position.2,
            reference_surfels.len(),
            candidate_surfels.len(),
            prepared_count,
            reference_opaque,
            difference.candidate_opaque_pixels,
            difference.mask_iou,
            difference.reference_recall,
            difference.candidate_precision,
            false_hole_fraction,
            contour_error.mean_pixels,
            contour_error.p95_pixels,
            contour_error.maximum_pixels,
            shading_error,
            legacy_difference.mask_iou,
            legacy_difference.reference_recall,
            legacy_difference.candidate_precision,
            legacy_false_hole_fraction,
            legacy_contour_error.mean_pixels,
            legacy_contour_error.p95_pixels,
            legacy_contour_error.maximum_pixels,
            legacy_shading_error,
            preparation_ms,
            legacy_timing.mean_ms,
            legacy_timing.median_ms,
            legacy_timing.p95_ms,
            legacy_timing.max_ms,
            candidate_timing.mean_ms,
            candidate_timing.median_ms,
            candidate_timing.p95_ms,
            candidate_timing.max_ms,
            speed_ratio,
            json_string(&reference_path.to_string_lossy()),
            json_string(&candidate_path.to_string_lossy()),
            json_string(&legacy_path.to_string_lossy()),
            json_string(&difference_path.to_string_lossy()),
            json_string(&legacy_difference_path.to_string_lossy()),
        ));
    }

    format!(
        concat!(
            "{{",
            "\"comparison_basis\":\"high-density field-surface samples with finite-difference field normals; not a legacy-renderer ground truth\",",
            "\"normal_angular_error_degrees\":{{",
            "\"compared_samples\":{},",
            "\"mean\":{:.8},\"median\":{:.8},\"p95\":{:.8},\"max\":{:.8}",
            "}},",
            "\"lighting\":\"normal-based diffuse lighting with the production SurfelRenderer\",",
            "\"views\":[{}]",
            "}}"
        ),
        normal_error.compared,
        normal_error.mean_degrees,
        normal_error.median_degrees,
        normal_error.p95_degrees,
        normal_error.maximum_degrees,
        entries.join(","),
    )
}

fn run_teapot_parity(
    commit_sha: &str,
    build_profile: &str,
    output_directory: &str,
    width: u32,
    height: u32,
    warmups: usize,
    measured: usize,
) -> String {
    // These loaders are the exact asset paths used by the interactive CPU
    // teapot and teapot-surfel application modes.
    let (legacy_pixels, legacy_count) =
        async_std::task::block_on(helpers::model_helper::load_msh_file_with_texture(2));
    let (surfels, surfel_count) =
        async_std::task::block_on(helpers::model_helper::load_msh_file_as_surfels(2));
    assert_eq!(
        legacy_count, surfel_count,
        "teapot source node counts differ"
    );
    assert_eq!(
        legacy_pixels.len(),
        surfels.len(),
        "teapot pixel/surfel array lengths differ"
    );

    // Match the application defaults from main.rs, including the legacy
    // mesh's initial X rotation and texture assignment performed by the loader.
    let view = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 25.0,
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
        scale: 1000.0,
    };
    let light = Light {
        x: 0.0,
        y: 0.0,
        z: 700.0,
        intensity: 500.0,
    };

    let (legacy_frame, legacy_timing) = render_with_timings(
        &legacy_pixels,
        &view,
        &light,
        width,
        height,
        warmups,
        measured,
    );
    let (surfel_frame, surfel_timing, surfel_preparation_ms, prepared_surfel_count) =
        render_surfel_with_timings(
            &surfels, &view, &light, width, height, warmups, measured, false,
        );
    assert_eq!(
        prepared_surfel_count,
        surfels.len(),
        "some teapot surfels were rejected during preparation"
    );

    let legacy_comparison_frame = cpu_bytes_to_surfel_order(&legacy_frame);
    let difference = compare_rendered_frames(&legacy_comparison_frame, &surfel_frame)
        .expect("teapot CPU Pixel and surfel output dimensions must match");
    let contour =
        symmetric_contour_distance(&legacy_comparison_frame, &surfel_frame, width, height)
            .expect("teapot comparison must produce non-empty silhouette contours");
    let shading_error = mean_shading_byte_error(&legacy_comparison_frame, &surfel_frame);

    let output = PathBuf::from(output_directory);
    fs::create_dir_all(&output).expect("could not create teapot parity output directory");
    let legacy_path = output.join("teapot-legacy-cpu.png");
    let surfel_path = output.join("teapot-oriented-surfels.png");
    let difference_path = output.join("teapot-parity-difference.png");
    save_rgba_png(
        &legacy_path,
        width,
        height,
        &cpu_bytes_to_rgba(&legacy_frame),
    );
    save_rgba_png(
        &surfel_path,
        width,
        height,
        &surfel_bytes_to_rgba(&surfel_frame),
    );
    save_rgba_png(
        &difference_path,
        width,
        height,
        &difference_visualization(&legacy_comparison_frame, &surfel_frame),
    );

    let speed_ratio = if surfel_timing.mean_ms > 0.0 {
        legacy_timing.mean_ms / surfel_timing.mean_ms
    } else {
        0.0
    };
    format!(
        concat!(
            "{{",
            "\"benchmark\":\"teapot_legacy_lighting_parity\",",
            "\"commit_sha\":{},",
            "\"build_profile\":{},",
            "\"width\":{},\"height\":{},",
            "\"mesh_node_count\":{},",
            "\"legacy_pixel_count\":{},",
            "\"surfel_count\":{},",
            "\"prepared_surfel_count\":{},",
            "\"view\":{{\"object_rotation_radians\":[0.0,0.0,25.0],\"camera_position\":[0.0,0.0,700.0],\"scale\":1000.0,\"z_offset\":50.0}},",
            "\"light\":{{\"position\":[0.0,0.0,700.0],\"intensity\":500.0}},",
            "\"normal_lighting\":false,",
            "\"mask_iou\":{:.8},",
            "\"reference_recall\":{:.8},",
            "\"candidate_precision\":{:.8},",
            "\"mean_absolute_byte_error\":{:.8},",
            "\"max_byte_error\":{},",
            "\"different_bytes\":{},",
            "\"symmetric_contour_distance_pixels\":{{\"mean\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"mean_shading_byte_error_on_overlap\":{:.8},",
            "\"surfel_preparation_ms\":{:.6},",
            "\"legacy_cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"oriented_surfel_cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"legacy_over_surfel_mean_frame_time_ratio\":{:.6},",
            "\"legacy_png\":{},\"surfel_png\":{},\"difference_png\":{}",
            "}}"
        ),
        json_string(commit_sha),
        json_string(build_profile),
        width,
        height,
        legacy_count,
        legacy_pixels.len(),
        surfels.len(),
        prepared_surfel_count,
        difference.mask_iou,
        difference.reference_recall,
        difference.candidate_precision,
        difference.mean_absolute_byte_error,
        difference.max_byte_error,
        difference.different_bytes,
        contour.mean_pixels,
        contour.p95_pixels,
        contour.maximum_pixels,
        shading_error,
        surfel_preparation_ms,
        legacy_timing.mean_ms,
        legacy_timing.median_ms,
        legacy_timing.p95_ms,
        legacy_timing.max_ms,
        surfel_timing.mean_ms,
        surfel_timing.median_ms,
        surfel_timing.p95_ms,
        surfel_timing.max_ms,
        speed_ratio,
        json_string(&legacy_path.to_string_lossy()),
        json_string(&surfel_path.to_string_lossy()),
        json_string(&difference_path.to_string_lossy()),
    )
}

fn run_gpu_surfel_teapot_comparison(
    commit_sha: &str,
    build_profile: &str,
    width: u32,
    height: u32,
    warmups: usize,
    measured: usize,
    output_directory: &str,
) -> String {
    assert!(width > 0 && height > 0 && measured > 0);
    let (surfels, node_count) =
        async_std::task::block_on(helpers::model_helper::load_msh_file_as_surfels(2));
    assert_eq!(
        node_count,
        surfels.len(),
        "teapot MSH node and surfel counts differ"
    );

    let view = ViewState {
        angle_x: 0.0,
        angle_y: 0.0,
        angle_z: 25.0,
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
        scale: 1000.0,
    };
    let light = Light {
        x: 0.0,
        y: 0.0,
        z: 700.0,
        intensity: 500.0,
    };

    let cpu_started = Instant::now();
    let mut cpu = SurfelFrameRenderer::new(&surfels, width, height, true);
    let cpu_preparation_ms = cpu_started.elapsed().as_secs_f64() * 1000.0;

    let gpu_init_started = Instant::now();
    let mut gpu =
        async_std::task::block_on(GpuSurfelFrameRenderer::new_profiled(&[], width, height));
    let gpu_initialization_ms = gpu_init_started.elapsed().as_secs_f64() * 1000.0;
    let gpu_upload_started = Instant::now();
    gpu.append_surfels(&surfels);
    let gpu_upload_ms = gpu_upload_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(
        cpu.surfel_count(),
        gpu.surfel_count(),
        "teapot CPU/GPU surfel counts differ"
    );

    for _ in 0..warmups {
        let _ = cpu.render(&view, &light);
        let _ = gpu.render(&view, &light);
    }

    let mut cpu_timings = Vec::with_capacity(measured);
    let mut gpu_timings = Vec::with_capacity(measured);
    let mut stage_samples = Vec::with_capacity(measured);
    let mut cpu_frame = Vec::new();
    let mut gpu_frame = Vec::new();
    for frame in 0..measured {
        if frame % 2 == 0 {
            let started = Instant::now();
            cpu_frame = cpu.render(&view, &light).to_vec();
            cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);

            let started = Instant::now();
            gpu_frame = gpu.render(&view, &light).to_vec();
            gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
            if let Some(stages) = gpu.stage_timings() {
                stage_samples.push(stages);
            }
        } else {
            let started = Instant::now();
            gpu_frame = gpu.render(&view, &light).to_vec();
            gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
            if let Some(stages) = gpu.stage_timings() {
                stage_samples.push(stages);
            }

            let started = Instant::now();
            cpu_frame = cpu.render(&view, &light).to_vec();
            cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
        }
    }

    let difference = compare_rendered_frames(&cpu_frame, &gpu_frame)
        .expect("teapot CPU/GPU frames must have equal dimensions");
    let contour_json = symmetric_contour_distance(&cpu_frame, &gpu_frame, width, height)
        .map(|metrics| {
            format!(
                r#"{{"mean":{:.6},"p95":{:.6},"max":{:.6}}}"#,
                metrics.mean_pixels, metrics.p95_pixels, metrics.maximum_pixels
            )
        })
        .unwrap_or_else(|| "null".to_string());
    let shading_error = mean_shading_byte_error(&cpu_frame, &gpu_frame);
    let cpu_stats = summarize_timings(&cpu_timings);
    let gpu_stats = summarize_timings(&gpu_timings);
    let adapter = gpu.diagnostics();

    let output = PathBuf::from(output_directory);
    fs::create_dir_all(&output).expect("could not create native GPU teapot output directory");
    let cpu_path = output.join("teapot-cpu-surfel-reference.png");
    let gpu_path = output.join("teapot-native-gpu-surfel.png");
    let difference_path = output.join("teapot-native-gpu-difference.png");
    save_rgba_png(&cpu_path, width, height, &surfel_bytes_to_rgba(&cpu_frame));
    save_rgba_png(&gpu_path, width, height, &surfel_bytes_to_rgba(&gpu_frame));
    save_rgba_png(
        &difference_path,
        width,
        height,
        &difference_visualization(&cpu_frame, &gpu_frame),
    );

    let gpu_buffer_estimate =
        gpu.surfel_count() * (80 + 96) + width as usize * height as usize * 16;
    format!(
        concat!(
            "{{",
            "\"schema_version\":1,",
            "\"benchmark\":\"native_wgpu_teapot_surfel\",",
            "\"commit_sha\":{},\"build_profile\":{},",
            "\"mesh_node_count\":{},\"surfel_count\":{},",
            "\"width\":{},\"height\":{},",
            "\"warmup_frames\":{},\"measured_frames\":{},",
            "\"cpu_preparation_ms\":{:.6},",
            "\"gpu_initialization_ms\":{:.6},\"gpu_upload_ms\":{:.6},",
            "\"estimated_gpu_buffer_bytes\":{},",
            "\"cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"gpu_frame_ms_including_readback\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"gpu_compute_stage_ms\":{},",
            "\"mask_iou\":{:.8},\"cpu_reference_recall\":{:.8},\"gpu_precision\":{:.8},",
            "\"mean_absolute_byte_error\":{:.8},\"max_byte_error\":{},",
            "\"mean_shading_byte_error_on_overlap\":{:.8},",
            "\"symmetric_contour_distance_pixels\":{},",
            "\"adapter\":{{\"name\":{},\"backend\":{},\"driver\":{},\"driver_info\":{},\"timestamp_queries_supported\":{}}},",
            "\"cpu_png\":{},\"gpu_png\":{},\"difference_png\":{}",
            "}}"
        ),
        json_string(commit_sha),
        json_string(build_profile),
        node_count,
        gpu.surfel_count(),
        width,
        height,
        warmups,
        measured,
        cpu_preparation_ms,
        gpu_initialization_ms,
        gpu_upload_ms,
        gpu_buffer_estimate,
        cpu_stats.mean_ms,
        cpu_stats.median_ms,
        cpu_stats.p95_ms,
        cpu_stats.max_ms,
        gpu_stats.mean_ms,
        gpu_stats.median_ms,
        gpu_stats.p95_ms,
        gpu_stats.max_ms,
        gpu_stage_timing_json(&stage_samples),
        difference.mask_iou,
        difference.reference_recall,
        difference.candidate_precision,
        difference.mean_absolute_byte_error,
        difference.max_byte_error,
        shading_error,
        contour_json,
        json_string(&adapter.adapter_name),
        json_string(&adapter.backend),
        json_string(&adapter.driver),
        json_string(&adapter.driver_info),
        adapter.adapter_supports_timestamp_queries,
        json_string(&cpu_path.to_string_lossy()),
        json_string(&gpu_path.to_string_lossy()),
        json_string(&difference_path.to_string_lossy()),
    )
}

fn gpu_stage_timing_json(samples: &[GpuStageTimings]) -> String {
    if samples.is_empty() {
        return "null".to_string();
    }

    let stats_json = |select: fn(&GpuStageTimings) -> f64| {
        let values: Vec<f64> = samples.iter().map(select).collect();
        let stats = summarize_timings(&values);
        format!(
            r#"{{"mean":{:.6},"median":{:.6},"p95":{:.6},"max":{:.6}}}"#,
            stats.mean_ms, stats.median_ms, stats.p95_ms, stats.max_ms
        )
    };

    format!(
        concat!(
            "{{",
            "\"clear\":{},",
            "\"transform\":{},",
            "\"depth\":{},",
            "\"owner\":{},",
            "\"shade\":{},",
            "\"transparent_depth\":{},",
            "\"transparent_owner\":{},",
            "\"transparent_resolve\":{}",
            "}}"
        ),
        stats_json(|timing| timing.clear_ms),
        stats_json(|timing| timing.transform_ms),
        stats_json(|timing| timing.depth_ms),
        stats_json(|timing| timing.owner_ms),
        stats_json(|timing| timing.shade_ms),
        stats_json(|timing| timing.transparent_depth_ms),
        stats_json(|timing| timing.transparent_owner_ms),
        stats_json(|timing| timing.transparent_resolve_ms),
    )
}

fn run_gpu_surfel_comparison(
    shape: &str,
    commit_sha: &str,
    build_profile: &str,
    result: &SamplingResult,
    repeat_factor: usize,
    width: u32,
    height: u32,
    pixels_per_world_unit: f32,
    warmups: usize,
    measured: usize,
    output_directory: &str,
) -> String {
    assert!(width > 0 && height > 0 && measured > 0 && repeat_factor > 0);
    let source_surfels = match shape {
        "independent-overlap-layers" => independent_overlap_layer_surfels(),
        "procedural-object-scene" => procedural_object_scene_surfels(),
        "coplanar-depth-tie" => coplanar_depth_tie_surfels(),
        "translucent-single-layer" => translucent_material_surfels(),
        "scale-sweep" => scale_sweep_surfels(),
        "closed-cavity-shell" => closed_cavity_surfels(),
        "enclosed-channel" => enclosed_channel_surfels(),
        _ => sampled_render_surfels(result),
    };
    let mut surfels = Vec::with_capacity(source_surfels.len().saturating_mul(repeat_factor));
    for _ in 0..repeat_factor {
        surfels.extend(source_surfels.iter().copied());
    }
    let mut cpu = SurfelFrameRenderer::new(&surfels, width, height, true);
    let mut gpu = async_std::task::block_on(GpuSurfelFrameRenderer::new_profiled(
        &surfels, width, height,
    ));
    assert_eq!(
        cpu.surfel_count(),
        gpu.surfel_count(),
        "CPU/GPU prepared surfel counts differ"
    );
    let adapter = gpu.diagnostics();

    let views = [
        ("front-key", (0.0, 0.0, 0.0), (2.5, 1.8, 3.2)),
        ("three-quarter-key", (0.35, 0.62, 0.12), (2.5, 1.8, 3.2)),
        ("grazing-key", (1.28, 0.18, 0.0), (2.5, 1.8, 3.2)),
        ("rotated-key", (-0.58, 0.92, 0.24), (2.5, 1.8, 3.2)),
        ("front-side", (0.0, 0.0, 0.0), (-2.5, 1.0, 2.0)),
        ("three-quarter-side", (0.35, 0.62, 0.12), (-2.5, 1.0, 2.0)),
        ("grazing-side", (1.28, 0.18, 0.0), (-2.5, 1.0, 2.0)),
        ("rotated-side", (-0.58, 0.92, 0.24), (-2.5, 1.0, 2.0)),
    ];

    let output = PathBuf::from(output_directory);
    fs::create_dir_all(&output).expect("could not create GPU surfel output directory");
    let mut view_entries = Vec::with_capacity(views.len());

    for (view_name, angles, light_position) in views {
        let view = qualification_view(angles, pixels_per_world_unit);
        let light = Light {
            x: light_position.0,
            y: light_position.1,
            z: light_position.2,
            intensity: 3.5,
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

        for run in 0..measured {
            if run % 2 == 0 {
                let started = Instant::now();
                cpu_frame = cpu.render(&view, &light).to_vec();
                cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);

                let started = Instant::now();
                gpu_frame = gpu.render(&view, &light).to_vec();
                gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
                if let Some(stages) = gpu.stage_timings() {
                    gpu_stage_samples.push(stages);
                }
            } else {
                let started = Instant::now();
                gpu_frame = gpu.render(&view, &light).to_vec();
                gpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
                if let Some(stages) = gpu.stage_timings() {
                    gpu_stage_samples.push(stages);
                }

                let started = Instant::now();
                cpu_frame = cpu.render(&view, &light).to_vec();
                cpu_timings.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }

        let difference = compare_rendered_frames(&cpu_frame, &gpu_frame)
            .expect("CPU/GPU surfel frame dimensions must match");
        let contour_json = symmetric_contour_distance(&cpu_frame, &gpu_frame, width, height)
            .map(|metrics| {
                format!(
                    r#"{{"mean":{:.6},"p95":{:.6},"max":{:.6}}}"#,
                    metrics.mean_pixels, metrics.p95_pixels, metrics.maximum_pixels,
                )
            })
            .unwrap_or_else(|| "null".to_string());
        let shading_error = mean_shading_byte_error(&cpu_frame, &gpu_frame);
        let cpu_stats = summarize_timings(&cpu_timings);
        let gpu_stats = summarize_timings(&gpu_timings);

        let stem = format!("{shape}-{view_name}");
        let cpu_path = output.join(format!("{stem}-cpu-reference.png"));
        let gpu_path = output.join(format!("{stem}-gpu-native.png"));
        let diff_path = output.join(format!("{stem}-difference.png"));
        save_rgba_png(&cpu_path, width, height, &surfel_bytes_to_rgba(&cpu_frame));
        save_rgba_png(&gpu_path, width, height, &surfel_bytes_to_rgba(&gpu_frame));
        save_rgba_png(
            &diff_path,
            width,
            height,
            &difference_visualization(&cpu_frame, &gpu_frame),
        );

        view_entries.push(format!(
            concat!(
                "{{",
                "\"view\":{},",
                "\"cpu_frame_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"gpu_frame_ms_including_readback\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
                "\"gpu_compute_stage_ms\":{},",
                "\"mask_iou\":{:.8},",
                "\"cpu_reference_recall\":{:.8},",
                "\"gpu_precision\":{:.8},",
                "\"mean_absolute_byte_error\":{:.8},",
                "\"max_byte_error\":{},",
                "\"different_bytes\":{},",
                "\"mean_shading_byte_error_on_overlap\":{:.8},",
                "\"symmetric_contour_distance_pixels\":{},",
                "\"cpu_png\":{},\"gpu_png\":{},\"difference_png\":{}",
                "}}"
            ),
            json_string(view_name),
            cpu_stats.mean_ms,
            cpu_stats.median_ms,
            cpu_stats.p95_ms,
            cpu_stats.max_ms,
            gpu_stats.mean_ms,
            gpu_stats.median_ms,
            gpu_stats.p95_ms,
            gpu_stats.max_ms,
            gpu_stage_timing_json(&gpu_stage_samples),
            difference.mask_iou,
            difference.reference_recall,
            difference.candidate_precision,
            difference.mean_absolute_byte_error,
            difference.max_byte_error,
            difference.different_bytes,
            shading_error,
            contour_json,
            json_string(&cpu_path.to_string_lossy()),
            json_string(&gpu_path.to_string_lossy()),
            json_string(&diff_path.to_string_lossy()),
        ));
    }

    format!(
        concat!(
            "{{",
            "\"schema_version\":1,",
            "\"benchmark\":\"native_wgpu_oriented_surfel_cpu_parity\",",
            "\"commit_sha\":{},",
            "\"build_profile\":{},",
            "\"shape\":{},",
            "\"source_surfel_count\":{},",
            "\"repeat_factor\":{},",
            "\"surfel_count\":{},",
            "\"width\":{},\"height\":{},",
            "\"warmup_frames\":{},\"measured_frames\":{},",
            "\"adapter\":{{\"name\":{},\"backend\":{},\"device_type\":{},\"driver\":{},\"driver_info\":{},",
            "\"vendor_id\":{},\"device_id\":{},\"max_storage_buffer_binding_size\":{},",
            "\"max_buffer_size\":{},\"max_compute_workgroups_per_dimension\":{},",
            "\"max_compute_workgroup_size_x\":{},\"max_compute_invocations_per_workgroup\":{},",
            "\"enabled_features\":{},\"timestamp_queries_supported\":{}}},",
            "\"gpu_timing_note\":\"GPU frame time includes compute submission and blocking readback. GPU stage values are hardware timestamp-query durations when supported. CPU frame time excludes SDL presentation.\",",
            "\"view_results\":[{}]",
            "}}"
        ),
        json_string(commit_sha),
        json_string(build_profile),
        json_string(shape),
        source_surfels.len(),
        repeat_factor,
        gpu.surfel_count(),
        width,
        height,
        warmups,
        measured,
        json_string(&adapter.adapter_name),
        json_string(&adapter.backend),
        json_string(&adapter.device_type),
        json_string(&adapter.driver),
        json_string(&adapter.driver_info),
        adapter.vendor_id,
        adapter.device_id,
        adapter.max_storage_buffer_binding_size,
        adapter.max_buffer_size,
        adapter.max_compute_workgroups_per_dimension,
        adapter.max_compute_workgroup_size_x,
        adapter.max_compute_invocations_per_workgroup,
        json_string(&adapter.enabled_features),
        adapter.adapter_supports_timestamp_queries,
        view_entries.join(","),
    )
}

fn result_json(
    shape: &str,
    commit_sha: &str,
    build_profile: &str,
    target_error: f32,
    warmups: usize,
    measured: usize,
    reference_sample_count: usize,
    timings: &[f64],
    result: &SamplingResult,
    coverage: CoverageMetrics,
    surfel_bytes: usize,
    legacy_pixel_count: usize,
    legacy_pixel_bytes: usize,
    legacy_pixel_checksum: f64,
    field_query_comparison: &str,
    gpu_field_query_comparison: &str,
    sampled_sdf_comparison: &str,
    cache_update_comparison: &str,
    render_comparison: &str,
) -> String {
    let mut sorted = timings.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    format!(
        concat!(
            "{{\n",
            "  \"schema_version\": 8,\n",
            "  \"benchmark\": \"renderer_qualification\",\n",
            "  \"commit_sha\": {},\n",
            "  \"build_profile\": {},\n",
            "  \"shape\": \"{}\",\n",
            "  \"target_error\": {:.6},\n",
            "  \"warmup_runs\": {},\n",
            "  \"measured_runs\": {},\n",
            "  \"generation_ms\": {{\"mean\": {:.6}, \"median\": {:.6}, \"p95\": {:.6}, \"max\": {:.6}}},\n",
            "  \"surfel_count\": {},\n",
            "  \"surfel_record_bytes\": {},\n",
            "  \"surfel_allocation_bytes\": {},\n",
            "  \"legacy_pixel_count\": {},\n",
            "  \"legacy_pixel_record_bytes\": {},\n",
            "  \"legacy_pixel_allocation_bytes\": {},\n",
            "  \"legacy_pixel_checksum\": {:.8},\n",
            "  \"visited_cells\": {},\n",
            "  \"rejected_cells\": {},\n",
            "  \"leaf_cells\": {},\n",
            "  \"maximum_leaf_diagonal\": {:.8},\n",
            "  \"maximum_surface_residual\": {:.8},\n",
            "  \"reference_surface_samples\": {},\n",
            "  \"coverage_distance\": {{\"mean\": {:.8}, \"median\": {:.8}, \"p95\": {:.8}, \"max\": {:.8}}},\n",
            "  \"coverage_within_target_error_fraction\": {:.8},\n",
            "  \"coverage_max_distance_over_target_error\": {:.8},\n",
            "  \"field_query_comparison\": {},\n",
            "  \"gpu_field_query_comparison\": {},\n",
            "  \"sampled_sdf_comparison\": {},\n",
            "  \"cache_update_comparison\": {},\n",
            "  \"render_comparison\": {}\n",
            "}}\n"
        ),
        json_string(commit_sha),
        json_string(build_profile),
        shape,
        target_error,
        warmups,
        measured,
        mean,
        median(&sorted),
        percentile_nearest_rank(&sorted, 95),
        sorted[sorted.len() - 1],
        result.surfels.len(),
        size_of::<Surfel>(),
        surfel_bytes,
        legacy_pixel_count,
        size_of::<crate::types::pixel::Pixel>(),
        legacy_pixel_bytes,
        legacy_pixel_checksum,
        result.visited_cells,
        result.rejected_cells,
        result.leaf_cells,
        result.maximum_cell_diagonal,
        result.maximum_surface_residual,
        reference_sample_count,
        coverage.mean_distance,
        coverage.median_distance,
        coverage.p95_distance,
        coverage.maximum_distance,
        coverage.within_target_error_fraction,
        coverage.maximum_distance_over_target_error,
        field_query_comparison,
        gpu_field_query_comparison,
        sampled_sdf_comparison,
        cache_update_comparison,
        render_comparison,
    )
}

fn benchmark_native_gpu_frames(
    renderer: &mut GpuSurfelFrameRenderer,
    view: &ViewState,
    light: &Light,
    warmups: usize,
    measured: usize,
) -> (Vec<u8>, TimingStats, Vec<GpuStageTimings>) {
    for _ in 0..warmups {
        let _ = renderer.render(view, light);
    }

    let mut wall_timings = Vec::with_capacity(measured);
    let mut stage_samples = Vec::with_capacity(measured);
    let mut frame = Vec::new();
    for _ in 0..measured {
        let started = Instant::now();
        frame = renderer.render(view, light).to_vec();
        wall_timings.push(started.elapsed().as_secs_f64() * 1000.0);
        if let Some(stages) = renderer.stage_timings() {
            stage_samples.push(stages);
        }
    }
    (frame, summarize_timings(&wall_timings), stage_samples)
}

fn run_gpu_surfel_capacity_smoke(
    commit_sha: &str,
    build_profile: &str,
    warmup_frames: usize,
    measured_frames: usize,
) -> String {
    const WIDTH: u32 = 512;
    const HEIGHT: u32 = 512;
    const SURFEL_BUDGET: usize = 350_000;
    assert!(
        measured_frames >= 2,
        "capacity A/B requires at least two measured frames"
    );

    let light = Light {
        x: 0.0,
        y: 0.0,
        z: 4.0,
        intensity: 3.0,
    };
    let view = qualification_view((0.0, 0.0, 0.0), 64.0);

    let points = field_query_points(SURFEL_BUDGET, 1.0);
    let surfels: Vec<RenderSurfel> = points
        .into_iter()
        .map(|point| {
            let position = SurfelVec3::new(point.x, point.y, point.z);
            let normal = position
                .normalized()
                .unwrap_or_else(|| SurfelVec3::new(0.0, 0.0, 1.0));
            RenderSurfel {
                position,
                normal,
                radius: 0.005,
                color: [0.72, 0.38, 0.91, 1.0],
            }
        })
        .collect();

    // Preserve the Phase 8 command stream as an A/B baseline. The grouped mode
    // changes only pass boundaries; both paths use identical data and shaders.
    let mut per_batch = async_std::task::block_on(GpuSurfelFrameRenderer::new_profiled_per_batch(
        &[],
        WIDTH,
        HEIGHT,
    ));
    let empty_frame = per_batch.render(&view, &light).to_vec();
    assert_eq!(empty_frame.len(), WIDTH as usize * HEIGHT as usize * 4);
    assert!(
        empty_frame.iter().all(|byte| *byte == 0),
        "empty GPU scene was not transparent"
    );
    per_batch.append_surfels(&surfels);
    assert_eq!(per_batch.surfel_count(), SURFEL_BUDGET);
    let per_batch_count = per_batch.batch_count();
    assert!(
        per_batch_count > 1,
        "350k-surfel smoke test did not exercise multi-batch dispatch"
    );
    let (baseline_frame, baseline_wall, baseline_stages) = benchmark_native_gpu_frames(
        &mut per_batch,
        &view,
        &light,
        warmup_frames,
        measured_frames,
    );
    drop(per_batch);

    let mut grouped =
        async_std::task::block_on(GpuSurfelFrameRenderer::new_profiled(&[], WIDTH, HEIGHT));
    grouped.append_surfels(&surfels);
    assert_eq!(grouped.surfel_count(), SURFEL_BUDGET);
    let grouped_batch_count = grouped.batch_count();
    assert_eq!(
        grouped_batch_count, per_batch_count,
        "A/B paths must use identical batch partitioning"
    );
    let (grouped_frame, grouped_wall, grouped_stages) =
        benchmark_native_gpu_frames(&mut grouped, &view, &light, warmup_frames, measured_frames);
    assert_eq!(
        baseline_frame, grouped_frame,
        "grouping batch dispatches changed the rendered output"
    );
    let nontransparent_pixels = grouped_frame
        .chunks_exact(4)
        .filter(|pixel| pixel[0] != 0)
        .count();
    assert!(
        nontransparent_pixels > 0,
        "max-budget scene produced no visible pixels"
    );

    assert!(
        grouped.resize(640, 480),
        "supported framebuffer resize was rejected"
    );
    let resized = grouped.render(&view, &light).to_vec();
    assert_eq!(resized.len(), 640 * 480 * 4);
    assert!(
        resized.chunks_exact(4).any(|pixel| pixel[0] != 0),
        "resized max-budget frame produced no visible pixels"
    );

    let adapter = grouped.diagnostics();
    let p95_improvement_percent = if baseline_wall.p95_ms > 0.0 {
        (baseline_wall.p95_ms - grouped_wall.p95_ms) / baseline_wall.p95_ms * 100.0
    } else {
        0.0
    };
    format!(
        concat!(
            "{{",
            "\"schema_version\":2,",
            "\"benchmark\":\"native_wgpu_surfel_capacity_ab\",",
            "\"commit_sha\":{},\"build_profile\":{},",
            "\"adapter\":{{\"name\":{},\"backend\":{},\"device_type\":{},\"driver\":{},\"driver_info\":{},",
            "\"vendor_id\":{},\"device_id\":{},\"max_storage_buffer_binding_size\":{},",
            "\"max_buffer_size\":{},\"max_compute_workgroups_per_dimension\":{},",
            "\"timestamp_queries_supported\":{}}},",
            "\"empty_scene_transparent\":true,",
            "\"surfel_budget\":{},\"batch_count\":{},",
            "\"warmup_frames\":{},\"measured_frames\":{},",
            "\"per_batch_passes\":{{\"wall_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},\"gpu_compute_stage_ms\":{}}},",
            "\"grouped_passes\":{{\"wall_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},\"gpu_compute_stage_ms\":{}}},",
            "\"p95_wall_improvement_percent\":{:.4},",
            "\"outputs_identical\":true,",
            "\"nontransparent_pixels\":{},",
            "\"resize_640x480_passed\":true",
            "}}"
        ),
        json_string(commit_sha),
        json_string(build_profile),
        json_string(&adapter.adapter_name),
        json_string(&adapter.backend),
        json_string(&adapter.device_type),
        json_string(&adapter.driver),
        json_string(&adapter.driver_info),
        adapter.vendor_id,
        adapter.device_id,
        adapter.max_storage_buffer_binding_size,
        adapter.max_buffer_size,
        adapter.max_compute_workgroups_per_dimension,
        adapter.adapter_supports_timestamp_queries,
        SURFEL_BUDGET,
        grouped_batch_count,
        warmup_frames,
        measured_frames,
        baseline_wall.mean_ms,
        baseline_wall.median_ms,
        baseline_wall.p95_ms,
        baseline_wall.max_ms,
        gpu_stage_timing_json(&baseline_stages),
        grouped_wall.mean_ms,
        grouped_wall.median_ms,
        grouped_wall.p95_ms,
        grouped_wall.max_ms,
        gpu_stage_timing_json(&grouped_stages),
        p95_improvement_percent,
        nontransparent_pixels,
    )
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let shape = argument(&args, "--shape", "sphere");
    let commit_sha = argument(&args, "--commit-sha", "unknown");
    let build_profile = argument(&args, "--build-profile", "unknown");
    if args
        .iter()
        .any(|value| value == "--gpu-surfel-capacity-smoke")
    {
        let warmups = nonnegative_usize(&args, "--gpu-surfel-smoke-warmup-frames", 30);
        let measured = positive_usize(&args, "--gpu-surfel-smoke-measure-frames", 120);
        let json = run_gpu_surfel_capacity_smoke(&commit_sha, &build_profile, warmups, measured);
        let output = argument(
            &args,
            "--gpu-surfel-smoke-output",
            "results/phase8/quality/capacity-smoke.json",
        );
        let path = PathBuf::from(output);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).expect("could not create GPU surfel smoke output directory");
        }
        fs::write(&path, &json).expect("could not write GPU surfel smoke JSON");
        println!("Native GPU surfel capacity smoke: {}", path.display());
        print!("{json}");
        return;
    }

    if args.iter().any(|value| value == "--gpu-surfel-teapot") {
        let output_directory = argument(
            &args,
            "--gpu-surfel-teapot-output-dir",
            "results/phase9/quality/teapot",
        );
        let output_json = argument(
            &args,
            "--gpu-surfel-teapot-output",
            "results/phase9/quality/teapot-native-gpu.json",
        );
        let width = positive_usize(&args, "--gpu-surfel-teapot-width", 800) as u32;
        let height = positive_usize(&args, "--gpu-surfel-teapot-height", 600) as u32;
        let warmups = nonnegative_usize(&args, "--gpu-surfel-teapot-warmup-frames", 30);
        let measured = positive_usize(&args, "--gpu-surfel-teapot-measure-frames", 120);
        let json = run_gpu_surfel_teapot_comparison(
            &commit_sha,
            &build_profile,
            width,
            height,
            warmups,
            measured,
            &output_directory,
        );
        let path = PathBuf::from(output_json);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).expect("could not create native GPU teapot JSON directory");
        }
        fs::write(&path, &json).expect("could not write native GPU teapot JSON");
        println!("Native GPU teapot comparison: {}", path.display());
        print!("{json}");
        return;
    }
    if args.iter().any(|value| value == "--teapot-parity") {
        let output_directory = argument(
            &args,
            "--teapot-parity-output",
            "results/phase7/quality/teapot",
        );
        let output_json = argument(
            &args,
            "--teapot-parity-json",
            "results/phase7/quality/teapot-parity.json",
        );
        let warmups = positive_usize(&args, "--teapot-parity-warmup-frames", 5);
        let measured = positive_usize(&args, "--teapot-parity-measure-frames", 60);
        let json = run_teapot_parity(
            &commit_sha,
            &build_profile,
            &output_directory,
            800,
            600,
            warmups,
            measured,
        );
        let path = PathBuf::from(output_json);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).expect("could not create teapot parity JSON directory");
        }
        fs::write(path, &json).expect("could not write teapot parity JSON");
        print!("{json}");
        return;
    }
    let target_error = positive_f32(&args, "--target-error", 0.15);
    let extent = positive_f32(&args, "--bounds-extent", 1.5);
    let warmups = positive_usize(&args, "--warmup-runs", 1);
    let measured = positive_usize(&args, "--measure-runs", 5);
    let reference_samples = positive_usize(&args, "--reference-samples", DEFAULT_REFERENCE_SAMPLES);
    let output = argument(&args, "--output", "");
    let render_enabled = args.iter().any(|value| value == "--render-comparison");
    let gpu_surfel_enabled = args.iter().any(|value| value == "--gpu-surfel-comparison");
    let gpu_surfel_output = argument(&args, "--gpu-surfel-output", "");
    let gpu_surfel_warmups = nonnegative_usize(&args, "--gpu-surfel-warmup-frames", 2);
    let gpu_surfel_measured = positive_usize(&args, "--gpu-surfel-measure-frames", 10);
    let gpu_surfel_repeat_factor = positive_usize(&args, "--gpu-surfel-repeat-factor", 1);
    let gpu_field_query_enabled = args
        .iter()
        .any(|value| value == "--gpu-field-query-comparison");
    let gpu_field_query_count = positive_usize(&args, "--gpu-query-count", 65_536);
    let gpu_field_query_warmups = positive_usize(&args, "--gpu-query-warmup-runs", 2);
    let gpu_field_query_measured = positive_usize(&args, "--gpu-query-measure-runs", 10);
    let sampled_sdf_enabled = args.iter().any(|value| value == "--sampled-sdf-comparison");
    let sampled_sdf_resolutions = positive_usize_list(&args, "--sdf-resolutions", "32,64,128");
    let sampled_sdf_query_count = positive_usize(&args, "--sdf-query-count", 65_536);
    let sampled_sdf_warmups = positive_usize(&args, "--sdf-query-warmup-runs", 2);
    let sampled_sdf_measured = positive_usize(&args, "--sdf-query-measure-runs", 10);
    let cache_update_enabled = args
        .iter()
        .any(|value| value == "--cache-update-comparison");
    let cache_update_measured = positive_usize(&args, "--cache-update-measure-runs", 5);
    let field_query_enabled = args.iter().any(|value| value == "--field-query-comparison");
    let field_query_count = positive_usize(&args, "--field-query-count", 65_536);
    let field_query_warmups = positive_usize(&args, "--field-query-warmup-runs", 2);
    let field_query_measured = positive_usize(&args, "--field-query-measure-runs", 10);
    let render_width = positive_usize(&args, "--render-width", 512) as u32;
    let render_height = positive_usize(&args, "--render-height", 512) as u32;
    let render_pixels_per_unit = positive_f32(&args, "--render-pixels-per-world-unit", 64.0);
    let render_reference_samples = positive_usize(&args, "--render-reference-samples", 65_536);
    let render_warmups = positive_usize(&args, "--render-warmup-frames", 1);
    let render_measured = positive_usize(&args, "--render-measure-frames", 3);
    let render_footprint_scales = positive_f32_list(&args, "--render-footprint-scales", "1.0");
    let render_output = argument(&args, "--render-output", "results/local/render-comparison");

    assert!(
        render_width > 0 && render_height > 0,
        "render dimensions must be positive"
    );

    let field = build_field(&shape);
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error))
        .expect("sampler configuration is invalid");
    let sample_bounds = bounds(extent);

    for _ in 0..warmups {
        sampler
            .sample(&field, sample_bounds)
            .expect("sampler warmup failed");
    }

    let mut timings = Vec::with_capacity(measured);
    let mut final_result = None;
    for _ in 0..measured {
        let started = Instant::now();
        let result = sampler
            .sample(&field, sample_bounds)
            .expect("surfel generation failed");
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
        final_result = Some(result);
    }

    let result = final_result.expect("at least one measured run is required");
    let reference_points = reference_surface_points(&field, extent, reference_samples);
    let coverage = coverage_metrics(&reference_points, &result.surfels, target_error);
    let allocation_bytes = result.surfels.capacity() * size_of::<Surfel>();
    let legacy_pixels = result.to_pixels(1, |_| [0.8, 0.8, 0.8, 1.0]);
    let legacy_pixel_allocation_bytes =
        legacy_pixels.capacity() * size_of::<crate::types::pixel::Pixel>();
    let legacy_pixel_checksum = legacy_pixels.iter().fold(0.0_f64, |sum, pixel| {
        sum + f64::from(pixel.id)
            + f64::from(pixel.x)
            + f64::from(pixel.y)
            + f64::from(pixel.z)
            + f64::from(pixel.r)
            + f64::from(pixel.g)
            + f64::from(pixel.b)
            + f64::from(pixel.a)
            + f64::from(pixel.size_factor)
    });
    let field_query_comparison = if field_query_enabled {
        run_field_query_comparison(
            &shape,
            &field,
            extent,
            field_query_count,
            field_query_warmups,
            field_query_measured,
        )
    } else {
        "null".to_string()
    };
    let gpu_field_query_comparison = if gpu_field_query_enabled {
        let points = field_query_points(gpu_field_query_count, extent);
        let primitive_result = gpu_query::run_gpu_field_query_case(
            &shape,
            &field,
            &points,
            gpu_field_query_warmups,
            gpu_field_query_measured,
        );
        let composite_field = composite_query_field();
        let composite_result = gpu_query::run_gpu_field_query_case(
            "composite-csg-transforms",
            &composite_field,
            &points,
            gpu_field_query_warmups,
            gpu_field_query_measured,
        );
        format!(
            r#"{{"query_distribution":"deterministic_low_discrepancy_volume","primitive":{},"composite":{}}}"#,
            primitive_result, composite_result,
        )
    } else {
        "null".to_string()
    };
    let sampled_sdf_comparison = if sampled_sdf_enabled {
        run_sampled_sdf_comparison(
            &shape,
            &field,
            extent,
            &sampled_sdf_resolutions,
            sampled_sdf_query_count,
            sampled_sdf_warmups,
            sampled_sdf_measured,
        )
    } else {
        "null".to_string()
    };
    let cache_update_comparison = if cache_update_enabled {
        run_cache_update_comparison(
            &shape,
            &field,
            sample_bounds,
            &sampler,
            cache_update_measured,
        )
    } else {
        "null".to_string()
    };
    let render_comparison = if render_enabled {
        run_render_comparison(
            &shape,
            &field,
            &result,
            extent,
            render_width,
            render_height,
            render_pixels_per_unit,
            render_reference_samples,
            render_warmups,
            render_measured,
            &render_footprint_scales,
            &render_output,
        )
    } else {
        "null".to_string()
    };
    if gpu_surfel_enabled {
        let gpu_surfel_image_output = if gpu_surfel_output.is_empty() {
            "results/phase8/quality/gpu-surfel".to_string()
        } else {
            // Keep PNG captures in a sibling directory, separate from the JSON file.
            PathBuf::from(&gpu_surfel_output)
                .with_extension("images")
                .to_string_lossy()
                .into_owned()
        };
        let gpu_json = run_gpu_surfel_comparison(
            &shape,
            &commit_sha,
            &build_profile,
            &result,
            gpu_surfel_repeat_factor,
            render_width,
            render_height,
            render_pixels_per_unit,
            gpu_surfel_warmups,
            gpu_surfel_measured,
            &gpu_surfel_image_output,
        );
        if !gpu_surfel_output.is_empty() {
            let path = PathBuf::from(&gpu_surfel_output);
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent).expect("could not create GPU surfel JSON directory");
            }
            fs::write(&path, &gpu_json).expect("could not write GPU surfel comparison JSON");
            println!("Native GPU surfel comparison: {}", path.display());
        } else {
            println!("{gpu_json}");
        }
    }

    let json = result_json(
        &shape,
        &commit_sha,
        &build_profile,
        target_error,
        warmups,
        measured,
        reference_samples,
        &timings,
        &result,
        coverage,
        allocation_bytes,
        legacy_pixels.len(),
        legacy_pixel_allocation_bytes,
        legacy_pixel_checksum,
        &field_query_comparison,
        &gpu_field_query_comparison,
        &sampled_sdf_comparison,
        &cache_update_comparison,
        &render_comparison,
    );

    if !output.is_empty() {
        let path = PathBuf::from(output);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).expect("could not create output directory");
        }
        fs::write(path, &json).expect("could not write benchmark JSON");
    }
    print!("{json}");
}

#[cfg(test)]
mod tests {
    use super::{
        analytic_fixture_normal, bounds, build_field, closed_cavity_field, closed_cavity_surfels,
        composite_query_field, coplanar_depth_tie_surfels, coverage_metrics, cpu_bytes_to_rgba,
        cpu_bytes_to_surfel_order, enclosed_channel_field, enclosed_channel_surfels,
        field_query_points, independent_overlap_layer_surfels, mean_shading_byte_error, median,
        normal_error_metrics, parse_positive_f32_list, parse_positive_usize_list,
        percentile_nearest_rank, procedural_object_scene_surfels, reference_surface_points,
        run_cache_update_comparison, run_field_query_case, run_sampled_sdf_case,
        scale_sweep_surfels, surfel_bytes_to_rgba, symmetric_contour_distance,
        translucent_material_surfels,
    };
    use crate::geometry::{
        implicit::Vec3,
        sampled_sdf::SampledSdf,
        sampling::{AdaptiveSurfelSampler, SamplerConfig, Surfel},
    };
    use crate::graphics::cpu_renderer::render_cpu_frame;
    use crate::graphics::surfel_renderer::{RenderSurfel, SurfelFrameRenderer, SurfelVec3};
    use crate::types::{light::Light, pixel::Pixel, view_state::ViewState};

    #[test]
    fn field_query_points_are_deterministic_and_bounded() {
        let first = field_query_points(257, 1.5);
        let second = field_query_points(257, 1.5);
        assert_eq!(first, second);
        assert_eq!(first.len(), 257);
        for point in first {
            assert!(point.x >= -1.5 && point.x <= 1.5);
            assert!(point.y >= -1.5 && point.y <= 1.5);
            assert!(point.z >= -1.5 && point.z <= 1.5);
        }
    }

    #[test]
    fn composite_tree_and_flat_query_benchmark_checks_matching_results() {
        let field = composite_query_field();
        let points = field_query_points(384, 1.5);
        let output = run_field_query_case("test-composite", &field, &points, 1, 2);
        assert!(output.contains("\"checksums_match\":true"));
        assert!(output.contains("\"instruction_record_bytes\":64"));
        assert!(output.contains("\"instruction_count\":"));
    }

    #[test]
    fn cache_update_benchmark_records_invalidation_and_rebuild() {
        let field = build_field("sphere");
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.25)).unwrap();
        let output = run_cache_update_comparison("sphere", &field, bounds(1.5), &sampler, 2);
        assert!(output.contains("\"final_revision\":2"));
        assert!(output.contains("\"cache_state_fresh_after_rebuild\":true"));
        assert!(output.contains("\"rebuild_ms\":"));
    }

    #[test]
    fn sampled_sdf_resolution_parser_rejects_invalid_and_duplicate_values() {
        assert_eq!(
            parse_positive_usize_list("16, 32,64").unwrap(),
            vec![16, 32, 64]
        );
        assert!(parse_positive_usize_list("").is_err());
        assert!(parse_positive_usize_list("1,8").is_err());
        assert!(parse_positive_usize_list("16,16").is_err());
        assert!(parse_positive_usize_list("16,NaN").is_err());
    }

    #[test]
    fn sampled_sdf_benchmark_reports_storage_error_and_query_cost() {
        let field = build_field("sphere");
        let points = field_query_points(256, 1.5);
        let output = run_sampled_sdf_case("test-sphere", &field, bounds(1.5), 16, &points, 1, 2);
        assert!(output.contains("\"resolution\":[16,16,16]"));
        assert!(output.contains("\"grid_storage_bytes\":16384"));
        assert!(output.contains("\"interpolation_error\":"));
        assert!(output.contains("\"sampled_grid_query_ms\":"));
    }

    #[test]
    fn sampled_sdf_reference_grid_matches_fixture_nodes() {
        let field = build_field("sphere");
        let grid = SampledSdf::build(&field, bounds(1.5), [9, 9, 9]).unwrap();
        assert_eq!(grid.sample_count(), 729);
    }

    #[test]
    fn rendered_frame_comparison_reports_mask_overlap_and_byte_error() {
        let reference = [255, 10, 10, 10, 255, 20, 20, 20, 0, 0, 0, 0];
        let candidate = [255, 10, 10, 10, 0, 0, 0, 0, 255, 30, 30, 30];
        let metrics = super::compare_rendered_frames(&reference, &candidate).unwrap();
        assert_eq!(metrics.candidate_opaque_pixels, 2);
        assert_eq!(metrics.intersection_pixels, 1);
        assert_eq!(metrics.union_pixels, 3);
        assert!((metrics.mask_iou - (1.0 / 3.0)).abs() < 1.0e-8);
        assert_eq!(metrics.reference_recall, 0.5);
        assert_eq!(metrics.candidate_precision, 0.5);
        assert_eq!(metrics.different_bytes, 8);
    }

    #[test]
    fn footprint_scale_list_parses_positive_unique_values() {
        assert_eq!(
            parse_positive_f32_list("0.5, 0.65,1.0").unwrap(),
            vec![0.5, 0.65, 1.0]
        );
        assert!(parse_positive_f32_list("").is_err());
        assert!(parse_positive_f32_list("0.5,NaN").is_err());
        assert!(parse_positive_f32_list("0.5,0").is_err());
        assert!(parse_positive_f32_list("0.5,0.5").is_err());
    }

    #[test]
    fn scaled_footprints_change_only_pixel_size_factor() {
        let source = [Pixel {
            id: 4,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            r: 0.1,
            g: 0.2,
            b: 0.3,
            a: 0.4,
            size_factor: 0.8,
        }];
        let scaled = super::scale_pixel_footprints(&source, 0.5);
        assert_eq!(scaled.len(), 1);
        assert_eq!(scaled[0].id, source[0].id);
        assert_eq!((scaled[0].x, scaled[0].y, scaled[0].z), (1.0, 2.0, 3.0));
        assert_eq!(
            (scaled[0].r, scaled[0].g, scaled[0].b, scaled[0].a),
            (0.1, 0.2, 0.3, 0.4)
        );
        assert!((scaled[0].size_factor - 0.4).abs() < f32::EPSILON);
        assert!((source[0].size_factor - 0.8).abs() < f32::EPSILON);
    }

    #[test]
    fn reference_pixel_size_maps_to_one_projected_pixel() {
        let pixels = super::reference_pixels(&[Vec3::ZERO], 64.0);
        assert_eq!(pixels.len(), 1);
        assert_eq!((64.0 * pixels[0].size_factor).ceil() as i32, 1);
    }

    #[test]
    fn cpu_projection_renders_the_reference_surface_without_sdl_window() {
        let field = build_field("sphere");
        let points = super::reference_surface_points(&field, 1.5, 1024);
        let pixels = super::reference_pixels(&points, 32.0);
        let view = ViewState {
            angle_x: 0.0,
            angle_y: 0.0,
            angle_z: 0.0,
            c_angle_x: 0.0,
            c_angle_y: 0.0,
            c_angle_z: 0.0,
            l_angle_x: 0.0,
            l_angle_y: 0.0,
            l_angle_z: 0.0,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_z: 20.0,
            ref_x: 0.0,
            ref_y: 0.0,
            ref_z: 0.0,
            z_offset: 1.0,
            scale: 640.0,
        };
        let light = Light {
            x: 0.0,
            y: 0.0,
            z: 20.0,
            intensity: 1000.0,
        };
        let frame = render_cpu_frame(&pixels, &view, &light, 128, 128);
        assert_eq!(frame.len(), 128 * 128 * 4);
        assert!(frame.chunks_exact(4).any(|pixel| pixel[0] != 0));
    }

    #[test]
    fn benchmark_fixtures_build_and_sample() {
        for shape in ["sphere", "rounded-box", "capsule", "composite"] {
            let field = build_field(shape);
            let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.25)).unwrap();
            let result = sampler.sample(&field, bounds(1.5)).unwrap();
            assert!(!result.surfels.is_empty(), "{shape}");
        }
    }

    #[test]
    fn summary_statistics_use_median_and_nearest_rank() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(median(&values), 3.0);
        assert_eq!(percentile_nearest_rank(&values, 95), 5.0);
    }

    #[test]
    fn benchmark_fixture_bounds_are_centered() {
        let field = build_field("sphere");
        assert!(field.sample(Vec3::ZERO).unwrap().value < 0.0);
        assert!(bounds(1.5).min.x < 0.0);
    }

    #[test]
    fn radial_reference_samples_lie_on_the_fixture_zero_set() {
        for shape in [
            "sphere",
            "rounded-box",
            "capsule",
            "hard-edge-box",
            "thin-cross",
            "thin-strip",
            "thin-rod",
            "narrow-bevel-box",
            "concave-notch",
            "overlap-lobes",
            "small-detail",
            "depth-scale",
        ] {
            let field = build_field(shape);
            let points = reference_surface_points(&field, 1.5, 128);
            assert_eq!(points.len(), 128);
            for point in points {
                let residual = field.sample(point).unwrap().value.abs();
                assert!(residual <= 2.0e-6, "{shape} reference residual {residual}");
            }
        }
    }

    #[test]
    fn phase11_fixtures_have_inside_origins_and_single_radial_exit_samples() {
        let shapes = [
            "hard-edge-box",
            "thin-cross",
            "thin-strip",
            "thin-limit-slab",
            "thin-rod",
            "narrow-bevel-box",
            "concave-notch",
            "overlap-lobes",
            "small-detail",
            "depth-scale",
            "lighting-material",
            "independent-overlap-layers",
            "procedural-object-scene",
            "coplanar-depth-tie",
            "translucent-single-layer",
            "scale-sweep",
            "closed-cavity-shell",
            "enclosed-channel",
        ];
        for shape in shapes {
            let field = build_field(shape);
            assert!(
                field.sample(Vec3::ZERO).unwrap().value < 0.0,
                "{shape} origin must be inside"
            );
            let points = reference_surface_points(&field, 1.5, 256);
            assert_eq!(points.len(), 256, "{shape} reference count changed");
            for point in points {
                let residual = field.sample(point).unwrap().value.abs();
                assert!(
                    residual <= 2.0e-5,
                    "{shape} radial reference residual {residual}"
                );
            }
        }
    }

    #[test]
    fn phase11_independent_overlap_layers_preserve_distinct_depths_and_materials() {
        let first = independent_overlap_layer_surfels();
        let second = independent_overlap_layer_surfels();
        assert!(!first.is_empty());
        assert_eq!(first.len(), second.len());
        let min_z = first
            .iter()
            .map(|surfel| surfel.position.z)
            .fold(f32::INFINITY, f32::min);
        let max_z = first
            .iter()
            .map(|surfel| surfel.position.z)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_z - min_z > 0.5,
            "independent layers lost depth separation"
        );
        for (a, b) in first.iter().zip(second.iter()) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.normal, b.normal);
            assert_eq!(a.radius, b.radius);
            assert_eq!(a.color, b.color);
        }
        let mut distinct_colors = Vec::new();
        for surfel in &first {
            if !distinct_colors.contains(&surfel.color) {
                distinct_colors.push(surfel.color);
            }
        }
        assert_eq!(distinct_colors.len(), 3, "expected three material colors");
    }

    #[test]
    fn phase11_fixtures_generate_repeatable_surfel_geometry() {
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.15)).unwrap();
        for shape in [
            "hard-edge-box",
            "thin-cross",
            "thin-strip",
            "thin-limit-slab",
            "thin-rod",
            "narrow-bevel-box",
            "concave-notch",
            "overlap-lobes",
            "small-detail",
            "depth-scale",
            "lighting-material",
            "procedural-object-scene",
            "coplanar-depth-tie",
            "translucent-single-layer",
            "scale-sweep",
            "closed-cavity-shell",
            "enclosed-channel",
        ] {
            let field = build_field(shape);
            let first = sampler.sample(&field, bounds(1.5)).unwrap();
            let second = sampler.sample(&field, bounds(1.5)).unwrap();
            assert!(!first.surfels.is_empty(), "{shape} produced no surfels");
            assert_eq!(
                first.surfels.len(),
                second.surfels.len(),
                "{shape} count changed"
            );
            for (a, b) in first.surfels.iter().zip(second.surfels.iter()) {
                assert_eq!(a.position, b.position, "{shape} position changed");
                assert_eq!(a.normal, b.normal, "{shape} normal changed");
                assert_eq!(a.radius, b.radius, "{shape} radius changed");
                assert_eq!(a.material_id, b.material_id, "{shape} material changed");
            }
        }
    }

    #[test]
    fn near_sampling_limit_slab_preserves_both_surface_faces() {
        let field = build_field("thin-limit-slab");
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.15)).unwrap();
        let first = sampler.sample(&field, bounds(1.5)).unwrap();
        let second = sampler.sample(&field, bounds(1.5)).unwrap();
        assert!(!first.surfels.is_empty());
        assert_eq!(first.surfels, second.surfels);

        let min_y = first
            .surfels
            .iter()
            .map(|surfel| surfel.position.y)
            .fold(f32::INFINITY, f32::min);
        let max_y = first
            .surfels
            .iter()
            .map(|surfel| surfel.position.y)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(min_y < -0.004, "lower slab face was not sampled: {min_y}");
        assert!(max_y > 0.010, "upper slab face was not sampled: {max_y}");

        for surfel in &first.surfels {
            let residual = field.sample(surfel.position).unwrap().value.abs();
            assert!(residual <= 2.0e-4, "near-limit surface residual {residual}");
        }
    }

    #[test]
    fn production_scene_fixture_combines_three_independent_cached_objects() {
        let first = procedural_object_scene_surfels();
        let second = procedural_object_scene_surfels();
        assert!(!first.is_empty());
        assert_eq!(first, second);
        let mut materials = Vec::new();
        for surfel in &first {
            let color = surfel.color;
            if !materials.contains(&color) {
                materials.push(color);
            }
        }
        assert_eq!(materials.len(), 3);
    }

    #[test]
    fn closed_cavity_and_enclosed_channel_preserve_internal_surfaces() {
        for (shape, field, surfels) in [
            (
                "closed-cavity-shell",
                closed_cavity_field(),
                closed_cavity_surfels(),
            ),
            (
                "enclosed-channel",
                enclosed_channel_field(),
                enclosed_channel_surfels(),
            ),
        ] {
            assert!(!surfels.is_empty(), "{shape} produced no surfels");
            assert!(
                surfels
                    .iter()
                    .any(|surfel| surfel.color == crate::geometry::demo::material_color(1)),
                "{shape} lost its outer surface"
            );
            assert!(
                surfels
                    .iter()
                    .any(|surfel| surfel.color == crate::geometry::demo::material_color(2)),
                "{shape} lost its internal cavity/channel surface"
            );
            for surfel in surfels {
                let residual = field
                    .sample(Vec3::new(
                        surfel.position.x,
                        surfel.position.y,
                        surfel.position.z,
                    ))
                    .unwrap()
                    .value
                    .abs();
                assert!(residual <= 2.0e-4, "{shape} surface residual {residual}");
            }
        }
    }

    #[test]
    fn scene_scale_sweep_keeps_all_four_transformed_object_sizes() {
        let surfels = scale_sweep_surfels();
        assert!(!surfels.is_empty());
        let expected = [
            (-0.90, 0.42, 1),
            (-0.30, 0.28, 2),
            (0.30, 0.18, 3),
            (0.90, 0.10, 4),
        ];
        for (center_x, radius, material_id) in expected {
            let mut max_distance = 0.0_f32;
            let mut count = 0usize;
            for surfel in surfels
                .iter()
                .filter(|surfel| surfel.color == crate::geometry::demo::material_color(material_id))
            {
                count += 1;
                let dx = surfel.position.x - center_x;
                let distance = (dx * dx
                    + surfel.position.y * surfel.position.y
                    + surfel.position.z * surfel.position.z)
                    .sqrt();
                max_distance = max_distance.max(distance);
            }
            assert!(count > 0, "scale level {material_id} was lost");
            assert!(
                max_distance > radius * 0.65,
                "scale level {material_id} collapsed: {max_distance}"
            );
            assert!(
                max_distance < radius * 1.25,
                "scale level {material_id} expanded: {max_distance}"
            );
        }
    }

    #[test]
    fn render_only_fixtures_encode_coplanar_and_translucent_cases() {
        let tied = coplanar_depth_tie_surfels();
        assert_eq!(tied.len(), 3);
        assert!(
            tied.iter()
                .all(|surfel| surfel.position == tied[0].position)
        );

        let translucent = translucent_material_surfels();
        assert_eq!(translucent.len(), 5);
        assert_eq!(translucent[0].color[3], 1.0);
        assert_eq!(translucent[1].color[3], 0.5);
        assert_eq!(translucent[4].color[3], 0.0);
    }

    #[test]
    fn analytic_fixture_gradients_match_known_cardinal_directions() {
        let cases = [
            ("sphere", Vec3::new(1.0, 0.0, 0.0), 1),
            ("rounded-box", Vec3::new(0.95, 0.0, 0.0), 2),
            ("capsule", Vec3::new(0.4, 0.0, 0.0), 3),
            ("composite", Vec3::new(0.5, 0.0, 0.0), 1),
        ];
        for (shape, position, material_id) in cases {
            let normal = analytic_fixture_normal(shape, position, material_id)
                .expect("fixture gradient should be defined");
            assert!((normal.x - 1.0).abs() < 1.0e-5, "{shape}: {normal:?}");
            assert!(normal.y.abs() < 1.0e-5, "{shape}: {normal:?}");
            assert!(normal.z.abs() < 1.0e-5, "{shape}: {normal:?}");
        }
    }

    #[test]
    fn analytic_normal_error_is_small_for_sphere_samples() {
        let field = build_field("sphere");
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.15)).unwrap();
        let sampled = sampler.sample(&field, bounds(1.5)).unwrap();
        let metrics = normal_error_metrics("sphere", &field, &sampled.surfels);
        assert!(metrics.compared > 0);
        assert!(
            metrics.mean_degrees < 2.0,
            "mean normal error: {}",
            metrics.mean_degrees
        );
        assert!(
            metrics.p95_degrees < 5.0,
            "p95 normal error: {}",
            metrics.p95_degrees
        );
    }

    #[test]
    fn offscreen_oriented_surfel_renderer_reuses_a_deterministic_frame_path() {
        let surfels = [RenderSurfel {
            position: SurfelVec3::new(0.0, 0.0, 0.0),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: 0.2,
            color: [0.8, 0.4, 0.2, 1.0],
        }];
        let view = ViewState {
            angle_x: 0.0,
            angle_y: 0.0,
            angle_z: 0.0,
            c_angle_x: 0.0,
            c_angle_y: 0.0,
            c_angle_z: 0.0,
            l_angle_x: 0.0,
            l_angle_y: 0.0,
            l_angle_z: 0.0,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_z: 20.0,
            ref_x: 0.0,
            ref_y: 0.0,
            ref_z: 0.0,
            z_offset: 1.0,
            scale: 640.0,
        };
        let light = Light {
            x: 0.0,
            y: 0.0,
            z: 4.0,
            intensity: 3.0,
        };
        let mut renderer = SurfelFrameRenderer::new(&surfels, 64, 64, true);
        assert_eq!(renderer.surfel_count(), 1);
        let first = renderer.render(&view, &light).to_vec();
        let second = renderer.render(&view, &light).to_vec();
        assert_eq!(first, second);
        assert_eq!(first.len(), 64 * 64 * 4);
        assert!(first.chunks_exact(4).any(|pixel| pixel[0] != 0));
    }

    #[test]
    fn symmetric_contour_distance_is_zero_for_identical_masks() {
        let mut frame = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                frame[(y * 8 + x) * 4] = 255;
            }
        }
        let metrics = symmetric_contour_distance(&frame, &frame, 8, 8).unwrap();
        assert_eq!(metrics.mean_pixels, 0.0);
        assert_eq!(metrics.p95_pixels, 0.0);
        assert_eq!(metrics.maximum_pixels, 0.0);
    }

    #[test]
    fn legacy_cpu_bytes_can_be_compared_in_surfel_channel_order() {
        assert_eq!(
            cpu_bytes_to_surfel_order(&[10, 40, 30, 20]),
            vec![10, 40, 30, 20]
        );
    }

    #[test]
    fn frame_byte_order_conversion_produces_canonical_rgba() {
        assert_eq!(cpu_bytes_to_rgba(&[10, 40, 30, 20]), vec![20, 30, 40, 10]);
        assert_eq!(
            surfel_bytes_to_rgba(&[10, 40, 30, 20]),
            vec![20, 30, 40, 10]
        );
    }

    #[test]
    fn shading_error_is_measured_only_where_both_frames_have_surface_coverage() {
        let reference = [255, 10, 20, 30, 255, 40, 50, 60, 0, 0, 0, 0];
        let candidate = [255, 10, 20, 30, 255, 45, 55, 65, 255, 90, 90, 90];
        // One of the two overlapping pixels is identical; the other differs
        // by five in each RGB channel, so the six-channel mean is 2.5.
        assert_eq!(mean_shading_byte_error(&reference, &candidate), 2.5);
    }

    #[test]
    fn coverage_reports_nearest_sample_distance_and_fraction() {
        let references = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)];
        let surfels = [
            Surfel {
                position: Vec3::new(0.1, 0.0, 0.0),
                normal: Vec3::new(1.0, 0.0, 0.0),
                radius: 0.05,
                material_id: 0,
            },
            Surfel {
                position: Vec3::new(0.9, 0.0, 0.0),
                normal: Vec3::new(1.0, 0.0, 0.0),
                radius: 0.05,
                material_id: 0,
            },
        ];
        let metrics = coverage_metrics(&references, &surfels, 0.15);
        assert!((metrics.mean_distance - 0.1).abs() < 1.0e-6);
        assert!((metrics.maximum_distance_over_target_error - (2.0 / 3.0)).abs() < 1.0e-6);
        assert_eq!(metrics.within_target_error_fraction, 1.0);
    }
}
