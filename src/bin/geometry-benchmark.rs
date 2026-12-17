#[path = "../geometry/mod.rs"]
mod geometry;

// The geometry module's legacy adapter is generic over appearance but targets
// the engine's Pixel record. Keep this benchmark binary independent of SDL.
mod types {
    pub mod pixel {
        #[derive(Clone, Copy, Debug)]
        pub struct Pixel {
            pub id: u32,
            pub x: f32,
            pub y: f32,
            pub z: f32,
            pub r: f32,
            pub g: f32,
            pub b: f32,
            pub a: f32,
            pub size_factor: f32,
        }
    }
}

use geometry::{
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingResult, Surfel},
};
use std::{
    env, fs,
    mem::size_of,
    path::PathBuf,
    time::Instant,
};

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

fn build_field(shape: &str) -> FieldProgram {
    match shape {
        "sphere" => FieldProgram::sphere(Vec3::ZERO, 1.0, 1),
        "rounded-box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.8, 0.65, 0.5),
            0.15,
            2,
        ),
        "capsule" => FieldProgram::capsule(
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
            0.4,
            3,
        ),
        _ => panic!("shape must be sphere, rounded-box, or capsule"),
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

fn result_json(
    shape: &str,
    target_error: f32,
    warmups: usize,
    measured: usize,
    timings: &[f64],
    result: &SamplingResult,
    surfel_bytes: usize,
    legacy_pixel_count: usize,
    legacy_pixel_bytes: usize,
    legacy_pixel_checksum: f64,
) -> String {
    let mut sorted = timings.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    format!(
        concat!(
            "{{\n",
            "  \"schema_version\": 1,\n",
            "  \"benchmark\": \"adaptive_surfel_generation\",\n",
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
            "  \"maximum_surface_residual\": {:.8}\n",
            "}}\n"
        ),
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
    )
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let shape = argument(&args, "--shape", "sphere");
    let target_error = positive_f32(&args, "--target-error", 0.15);
    let extent = positive_f32(&args, "--bounds-extent", 1.5);
    let warmups = positive_usize(&args, "--warmup-runs", 1);
    let measured = positive_usize(&args, "--measure-runs", 5);
    let output = argument(&args, "--output", "");

    let field = build_field(&shape);
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error))
        .expect("sampler configuration is invalid");
    let sample_bounds = bounds(extent);

    for _ in 0..warmups {
        sampler.sample(&field, sample_bounds).expect("sampler warmup failed");
    }

    let mut timings = Vec::with_capacity(measured);
    let mut final_result = None;
    for _ in 0..measured {
        let started = Instant::now();
        let result = sampler.sample(&field, sample_bounds)
            .expect("surfel generation failed");
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
        final_result = Some(result);
    }

    let result = final_result.expect("at least one measured run is required");
    let allocation_bytes = result.surfels.capacity() * size_of::<Surfel>();
    let legacy_pixels = result.to_pixels(1, |_| [0.8, 0.8, 0.8, 1.0]);
    let legacy_pixel_allocation_bytes = legacy_pixels.capacity()
        * size_of::<crate::types::pixel::Pixel>();
    let legacy_pixel_checksum = legacy_pixels.iter().fold(0.0_f64, |sum, pixel| {
        sum + f64::from(pixel.id)
            + f64::from(pixel.x) + f64::from(pixel.y) + f64::from(pixel.z)
            + f64::from(pixel.r) + f64::from(pixel.g)
            + f64::from(pixel.b) + f64::from(pixel.a)
            + f64::from(pixel.size_factor)
    });
    let json = result_json(
        &shape,
        target_error,
        warmups,
        measured,
        &timings,
        &result,
        allocation_bytes,
        legacy_pixels.len(),
        legacy_pixel_allocation_bytes,
        legacy_pixel_checksum,
    );

    if !output.is_empty() {
        let path = PathBuf::from(output);
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent).expect("could not create output directory");
        }
        fs::write(path, &json).expect("could not write benchmark JSON");
    }
    print!("{json}");
}

#[cfg(test)]
mod tests {
    use super::{build_field, bounds, median, percentile_nearest_rank};
    use crate::geometry::{implicit::Vec3, sampling::{AdaptiveSurfelSampler, SamplerConfig}};

    #[test]
    fn benchmark_fixtures_build_and_sample() {
        for shape in ["sphere", "rounded-box", "capsule"] {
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
}
