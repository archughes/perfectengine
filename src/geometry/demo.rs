use super::implicit::{FieldProgram, Vec3};
use super::sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingResult};
use crate::types::pixel::Pixel;

/// Geometry generated from implicit fields for the interactive application demo.
pub struct SurfelDemoScene {
    pub samples: SamplingResult,
}

impl SurfelDemoScene {
    /// Compatibility path through the existing Pixel/WESL renderers.
    pub fn to_legacy_pixels(&self) -> Vec<Pixel> {
        self.samples.to_pixels(7, material_color)
    }
}

pub fn build_surfel_demo_scene() -> Result<SurfelDemoScene, String> {
    build_surfel_demo_scene_with_config(3.5, 350_000, 2_000_000)
}

/// Shared scene builder with explicit work limits so unit tests can exercise
/// the production geometry at a coarser sampling density.
fn build_surfel_demo_scene_with_config(
    target_error: f32,
    max_surfels: usize,
    max_cells: usize,
) -> Result<SurfelDemoScene, String> {
    let sphere = FieldProgram::sphere(Vec3::new(-92.0, 0.0, 0.0), 96.0, 1)
        .map_err(|error| format!("sphere construction failed: {error:?}"))?;

    let rounded_box = FieldProgram::rounded_box(
        Vec3::ZERO,
        Vec3::new(78.0, 78.0, 78.0),
        18.0,
        2,
    )
    .map_err(|error| format!("rounded-box construction failed: {error:?}"))?
    .transformed(
        Vec3::new(82.0, 0.0, 0.0),
        Vec3::new(0.16, 0.22, 0.20),
        1.0,
    )
    .map_err(|error| format!("rounded-box transform failed: {error:?}"))?;

    let cutout = FieldProgram::sphere(Vec3::new(107.0, 0.0, 78.0), 31.0, 4)
        .map_err(|error| format!("cutout construction failed: {error:?}"))?;
    let rounded_box = FieldProgram::difference(rounded_box, cutout, 4);

    let capsule = FieldProgram::capsule(
        Vec3::new(-12.0, -132.0, 8.0),
        Vec3::new(52.0, 132.0, -8.0),
        29.0,
        3,
    )
    .map_err(|error| format!("capsule construction failed: {error:?}"))?;

    let field = FieldProgram::union(FieldProgram::union(sphere, rounded_box), capsule);

    let mut config = SamplerConfig::for_error(target_error);
    config.max_depth = 10;
    config.max_surfels = max_surfels;
    config.max_cells = max_cells;

    let sampler = AdaptiveSurfelSampler::new(config)
        .map_err(|error| format!("surfel sampler configuration failed: {error:?}"))?;
    let bounds = Aabb::new(
        Vec3::new(-205.0, -180.0, -120.0),
        Vec3::new(195.0, 180.0, 125.0),
    )
    .map_err(|error| format!("surfel bounds are invalid: {error:?}"))?;
    let samples = sampler
        .sample(&field, bounds)
        .map_err(|error| format!("implicit-field sampling failed: {error:?}"))?;

    if samples.surfels.is_empty() {
        return Err("implicit-field sampling produced an empty scene".to_owned());
    }

    Ok(SurfelDemoScene { samples })
}

/// Shared material palette for the oriented-surfel and legacy Pixel paths.
pub fn material_color(material_id: u32) -> [f32; 4] {
    match material_id {
        1 => [0.94, 0.28, 0.18, 1.0],
        2 => [0.18, 0.64, 0.95, 1.0],
        3 => [0.98, 0.78, 0.20, 1.0],
        4 => [0.76, 0.34, 0.88, 1.0],
        _ => [0.88, 0.90, 0.94, 1.0],
    }
}

#[cfg(test)]
mod tests {
    use super::{build_surfel_demo_scene_with_config, material_color};

    #[test]
    fn material_palette_is_stable_and_opaque() {
        for material_id in 1..=4 {
            let color = material_color(material_id);
            assert!(color.iter().all(|channel| channel.is_finite()));
            assert_eq!(color[3], 1.0);
            assert!(color[..3].iter().all(|channel| (0.0..=1.0).contains(channel)));
        }
    }

    #[test]
    fn application_demo_generates_bounded_surfel_geometry() {
        // Exercise the exact production scene composition without paying the
        // full interactive-demo sampling cost on every unit-test run.
        const TEST_TARGET_ERROR: f32 = 10.0;
        const TEST_MAX_SURFELS: usize = 50_000;
        const TEST_MAX_CELLS: usize = 250_000;

        let scene = build_surfel_demo_scene_with_config(
            TEST_TARGET_ERROR,
            TEST_MAX_SURFELS,
            TEST_MAX_CELLS,
        )
        .expect("demo geometry should sample successfully");

        assert!(!scene.samples.surfels.is_empty());
        assert!(scene.samples.visited_cells > 0);
        assert!(scene.samples.visited_cells <= TEST_MAX_CELLS);
        assert!(scene.samples.surfels.len() <= TEST_MAX_SURFELS);
        assert!(scene.samples.maximum_cell_diagonal <= TEST_TARGET_ERROR + 1.0e-4);
        assert!(scene.samples.maximum_surface_residual.is_finite());
        assert!(scene.samples.surfels.iter().all(|surfel| {
            surfel.position.x.is_finite()
                && surfel.position.y.is_finite()
                && surfel.position.z.is_finite()
                && surfel.normal.length() > 0.9
                && surfel.radius.is_finite()
                && surfel.radius > 0.0
        }));
    }
}
