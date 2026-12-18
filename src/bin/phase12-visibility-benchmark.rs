#[allow(dead_code)]
#[path = "../geometry/mod.rs"]
mod geometry;

use geometry::{
    demo::build_interactive_fixture,
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, Surfel},
    visibility::{
        ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityView,
    },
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

fn build_fixture(name: &str) -> Vec<Surfel> {
    if let Some(surfels) = renderer_authored_fixture(name) {
        return surfels;
    }
    build_interactive_fixture(name).unwrap_or_else(|error| {
        panic!(
            "Could not build Phase 12 fixture '{name}': {error}. \
             The translucent renderer-only fixture is excluded because its alpha values \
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

fn benchmark_fixture(
    name: &str,
    surfels: Vec<Surfel>,
    projection_scale: f32,
    target_pixels: f32,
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
        target_projected_diameter_pixels: 0.000_001,
        ..SelectionConfig::default()
    };
    let adaptive_config = SelectionConfig {
        target_projected_diameter_pixels: target_pixels,
        ..SelectionConfig::default()
    };

    println!();
    println!("fixture={name}");
    println!(
        "source_surfels={} source_bytes={} hierarchy_nodes={} hierarchy_build_ms={tree_build_ms:.3}",
        surfels.len(),
        surfels.len() * size_of::<Surfel>(),
        tree.cluster_count(),
    );
    println!("view,visible_fixed,adaptive_output,reduction_pct,culled_clusters,collapsed_clusters,represented_surfels,fixed_query_ms,adaptive_query_ms");

    let mut total_fixed = 0usize;
    let mut total_adaptive = 0usize;
    let mut total_fixed_ms = 0.0;
    let mut total_adaptive_ms = 0.0;

    for view_index in 0..8 {
        let angle = view_index as f32 * (std::f32::consts::TAU / 8.0);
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

        let fixed_started = Instant::now();
        let fixed = tree.select(view, fixed_config)
            .unwrap_or_else(|error| panic!("{name}: fixed selection failed: {error:?}"));
        let fixed_ms = fixed_started.elapsed().as_secs_f64() * 1000.0;

        let adaptive_started = Instant::now();
        let adaptive = tree.select(view, adaptive_config)
            .unwrap_or_else(|error| panic!("{name}: adaptive selection failed: {error:?}"));
        let adaptive_ms = adaptive_started.elapsed().as_secs_f64() * 1000.0;

        let reduction = if fixed.surfels.is_empty() {
            0.0
        } else {
            (1.0 - adaptive.surfels.len() as f64 / fixed.surfels.len() as f64) * 100.0
        };

        println!(
            "{view_index},{},{},{reduction:.2},{},{},{},{fixed_ms:.3},{adaptive_ms:.3}",
            fixed.surfels.len(),
            adaptive.surfels.len(),
            adaptive.stats.culled_clusters,
            adaptive.stats.collapsed_clusters,
            adaptive.stats.represented_surfels,
        );

        total_fixed += fixed.surfels.len();
        total_adaptive += adaptive.surfels.len();
        total_fixed_ms += fixed_ms;
        total_adaptive_ms += adaptive_ms;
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
    let mut previous: Option<HashSet<(u32, u32, u32, u32, u32, u32, u32, u32)>> = None;
    let mut maximum_count_delta = 0usize;
    let mut maximum_churn = 0.0_f64;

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
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let target_error = positive_f32(&args, "--target-error", 0.08);
    let projection_scale = positive_f32(&args, "--projection-scale", 18.0);
    let target_pixels = positive_f32(&args, "--target-pixels", 2.0);

    if has_flag(&args, "--all-fixtures") {
        println!("Phase 12 full fixture selector sweep");
        println!("Included: geometry-backed Phase 11 fixtures and Phase 7/9/8 stress profiles.");
        println!("Excluded: Teapot/Cube assets (asset-loading path) and Translucent Single Layer (alpha is not in Surfel).");
        for name in FIXTURE_SWEEP {
            let sampling_started = Instant::now();
            let surfels = build_fixture(name);
            let sampling_ms = sampling_started.elapsed().as_secs_f64() * 1000.0;
            println!("fixture_build_ms={sampling_ms:.3}");
            benchmark_fixture(name, surfels, projection_scale, target_pixels);
        }
    } else {
        let explicit_fixture = option(&args, "--fixture", "");
        let surfels = if !explicit_fixture.is_empty() {
            let started = Instant::now();
            let samples = build_fixture(&explicit_fixture);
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
        benchmark_fixture(&name, surfels, projection_scale, target_pixels);
    }

    println!();
    println!("NOTE: selector-only CPU measurements; no rasterization, image-error, GPU upload, or end-to-end frame-time cost is included.");
    println!("NOTE: orbit churn is a selector-membership diagnostic, not a perceptual popping score; do not add hysteresis solely from this metric.");
}
