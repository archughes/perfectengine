#[allow(dead_code)]
#[path = "../geometry/mod.rs"]
mod geometry;

use geometry::{
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig},
    visibility::{
        ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityView,
    },
};
use std::{
    env,
    time::Instant,
};

fn option(args: &[String], name: &str, default: &str) -> String {
    args.iter()
        .position(|argument| argument == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| default.to_string())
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

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let shape = option(&args, "--shape", "rounded-box");
    let target_error = positive_f32(&args, "--target-error", 0.08);
    let projection_scale = positive_f32(&args, "--projection-scale", 18.0);
    let target_pixels = positive_f32(&args, "--target-pixels", 2.0);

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

    let tree_started = Instant::now();
    let tree = SurfelClusterTree::build(
        &sampled.surfels,
        ClusterBuildConfig::default(),
    ).expect("cluster hierarchy construction failed");
    let tree_build_ms = tree_started.elapsed().as_secs_f64() * 1000.0;

    let fixed_config = SelectionConfig {
        target_projected_diameter_pixels: 0.000_001,
        ..SelectionConfig::default()
    };
    let adaptive_config = SelectionConfig {
        target_projected_diameter_pixels: target_pixels,
        ..SelectionConfig::default()
    };

    println!("Phase 12 visibility selector benchmark");
    println!("shape={shape} target_error={target_error:.5} projection_scale={projection_scale:.3} target_pixels={target_pixels:.3}");
    println!("source_surfels={} visited_cells={} tree_nodes={}", sampled.surfels.len(), sampled.visited_cells, tree.cluster_count());
    println!("sampling_ms={sampling_ms:.3} hierarchy_build_ms={tree_build_ms:.3}");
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
            Vec3::new(0.0, 0.0, 10.0),
            0.05,
            projection_scale,
            800,
            600,
        );

        let fixed_started = Instant::now();
        let fixed = tree.select(view, fixed_config)
            .expect("fixed-density visibility selection failed");
        let fixed_ms = fixed_started.elapsed().as_secs_f64() * 1000.0;

        let adaptive_started = Instant::now();
        let adaptive = tree.select(view, adaptive_config)
            .expect("adaptive visibility selection failed");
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
    println!("NOTE: selector-only CPU measurements; no rasterization, image-error, temporal-stability, or GPU upload cost is included.");
}
