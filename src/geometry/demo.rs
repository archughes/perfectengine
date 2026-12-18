use super::{
    cache::ProceduralGeometry,
    implicit::{FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingResult, Surfel},
    scene::{ProceduralScene, SceneNode, SceneTransform},
};
use crate::types::{material::{Material, MaterialId, MaterialTable}, pixel::Pixel};
use std::sync::OnceLock;

/// Geometry generated from implicit fields for the interactive application demo.
pub struct SurfelDemoScene {
    pub samples: SamplingResult,
    pub procedural_scene: ProceduralScene,
    pub sampler_config: SamplerConfig,
    pub bounds: Aabb,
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
    let sphere = FieldProgram::sphere(Vec3::ZERO, 96.0, 1)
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

    let cutout = FieldProgram::sphere(Vec3::ZERO, 31.0, 4)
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
    // Sample through the same scene graph/cache that the adaptive runtime will
    // consume. This avoids a parallel standalone hierarchy built from a flattened copy.
    let mut procedural_scene = ProceduralScene::with_objects([
        ProceduralGeometry::new(field),
    ]);
    procedural_scene
        .rebuild_surfels(&sampler, bounds)
        .map_err(|error| format!("implicit-field scene sampling failed: {error:?}"))?;

    let samples = {
        let cached_results = procedural_scene
            .cached_sampling_results(&sampler, bounds)
            .ok_or_else(|| "implicit-field scene cache was not fresh after sampling".to_owned())?;
        cached_results
            .first()
            .copied()
            .cloned()
            .ok_or_else(|| "implicit-field sampling produced no geometry".to_owned())?
    };

    if samples.surfels.is_empty() {
        return Err("implicit-field sampling produced an empty scene".to_owned());
    }

    Ok(SurfelDemoScene {
        samples,
        procedural_scene,
        sampler_config: config,
        bounds,
    })
}

/// Canonical append-only material table shared by procedural geometry adapters.
pub fn demo_material_table() -> &'static MaterialTable {
    static MATERIALS: OnceLock<MaterialTable> = OnceLock::new();
    MATERIALS.get_or_init(|| {
        let fallback = Material::new([0.88, 0.90, 0.94], 1.0, 0.90, 0.0, 0.5)
            .expect("the built-in fallback material is valid");
        let mut table = MaterialTable::with_default(fallback);
        // Keep the historical palette IDs/colors stable while giving the
        // opt-in GGX mode representative matte, polished, and metallic values.
        let palette = [
            ([0.94, 0.28, 0.18], 0.78, 0.0, 1.0),
            ([0.18, 0.64, 0.95], 0.18, 0.0, 1.0),
            ([0.98, 0.78, 0.20], 0.32, 0.92, 1.0),
            ([0.76, 0.34, 0.88], 0.48, 0.05, 0.8),
        ];
        for (base_color, roughness, metallic, specular) in palette {
            let material = Material::new(
                base_color,
                1.0,
                roughness,
                metallic,
                specular,
            )
            .expect("the built-in material palette is valid");
            table.insert(material)
                .expect("the built-in material palette IDs are available");
        }
        table
    })
}

/// Compatibility adapter for legacy Pixel and RenderSurfel color callers.
pub fn material_color(material_id: u32) -> [f32; 4] {
    let material = demo_material_table().resolve(MaterialId(material_id));
    let [red, green, blue] = material.base_color();
    [red, green, blue, material.opacity()]
}


/// Interactive scene/fixture catalogue displayed by the SDL dropdown.
/// The first three entries are supplied by the application because they load
/// the legacy cube and MSH teapot assets; all remaining entries are sampled here.
pub fn interactive_fixture_names() -> &'static [&'static str] {
    &[
        "Default Scene (Teapot + Cube)",
        "Teapot",
        "Cube",
        "Field Demo",
        "Transparency: Single Layer",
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
        "Coplanar Depth Tie",

        "Scale Sweep",
        "Closed Cavity Shell",
        "Enclosed Channel",
        "Benchmark: Synthetic Sphere (350k)",
        "Benchmark: Synthetic Cube",
        "Benchmark: High Overlap",
        "Benchmark: Large Splats",
        "Benchmark: 8x Duplicate Overlap",
    ]
}

/// Builds one of the geometry-backed interactive fixtures at application scale.
/// Render-only depth-tie and transparency fixtures are assembled by the renderer
/// application because their authored alpha/color values are not field materials.
pub fn build_interactive_fixture(name: &str) -> Result<Vec<Surfel>, String> {
    match name {
        "Field Demo" => {
            let scene = build_surfel_demo_scene()?;
            Ok(scene.samples.surfels)
        }
        "Benchmark: Synthetic Sphere (350k)" => {
            Ok(benchmark_stress_surfels(name, 350_000))
        }
        "Benchmark: Synthetic Cube" => {
            Ok(benchmark_stress_surfels(name, 100_000))
        }
        "Benchmark: High Overlap" => {
            Ok(benchmark_stress_surfels(name, 100_000))
        }
        "Benchmark: Large Splats" => {
            Ok(benchmark_stress_surfels(name, 100_000))
        }
        "Benchmark: 8x Duplicate Overlap" => duplicate_overlap_surfel_samples(3.0),
        "Sphere" | "Rounded Box" | "Capsule" | "CSG Composite"
        | "Hard Edge Box" | "Narrow Bevel Box" | "Thin Cross"
        | "Thin Strip" | "Thin Limit Slab" | "Thin Rod" | "Concave Notch"
        | "Overlap Lobes" | "Depth Scale" | "Small Detail" | "Lighting Material" => {
            let field = interactive_fixture_field(name)?;
            let target_error = match name {
                "Thin Limit Slab" => 0.9,
                "Thin Strip" | "Thin Cross" | "Thin Rod" => 1.6,
                "Small Detail" => 1.4,
                _ => 3.0,
            };
            sample_scaled_interactive_field(field, 100.0, target_error)
        }
        "Independent Overlap Layers" => independent_overlap_surfel_samples(3.0),
        "Procedural Object Scene" => procedural_scene_surfel_samples(2.4),
        "Scale Sweep" => scale_sweep_surfel_samples(2.2),
        "Closed Cavity Shell" => {
            sample_scaled_interactive_field(closed_cavity_field()?, 100.0, 2.4)
        }
        "Enclosed Channel" => {
            sample_scaled_interactive_field(enclosed_channel_field()?, 100.0, 2.0)
        }
        "Coplanar Depth Tie" | "Transparency: Single Layer" => {
            Err(format!("{name} is a renderer-authored fixture"))
        }
        _ => Err(format!("Unknown interactive fixture: {name}")),
    }
}

/// Builds geometry-backed Phase 12 inputs at a caller-selected normalized sampling error.
///
/// Most interactive fixtures are scaled by 100 for convenient viewing. The error is
/// scaled by the same factor here so the qualification density matches the equivalent
/// unit-scale Phase 11 geometry rather than the intentionally denser/coarser HUD preview.
pub fn build_interactive_fixture_for_qualification(
    name: &str,
    target_error: f32,
) -> Result<Vec<Surfel>, String> {
    if !target_error.is_finite() || target_error <= 0.0 {
        return Err("qualification target error must be finite and positive".to_owned());
    }

    let world_error = target_error * 100.0;
    match name {
        "Field Demo" => {
            let scene = build_surfel_demo_scene_with_config(
                world_error,
                350_000,
                2_000_000,
            )?;
            Ok(scene.samples.surfels)
        }
        "Sphere" | "Rounded Box" | "Capsule" | "CSG Composite"
        | "Hard Edge Box" | "Narrow Bevel Box" | "Thin Cross"
        | "Thin Strip" | "Thin Limit Slab" | "Thin Rod" | "Concave Notch"
        | "Overlap Lobes" | "Depth Scale" | "Small Detail" | "Lighting Material" => {
            sample_scaled_interactive_field(
                interactive_fixture_field(name)?,
                100.0,
                world_error,
            )
        }
        "Independent Overlap Layers" => independent_overlap_surfel_samples(world_error),
        "Procedural Object Scene" => procedural_scene_surfel_samples(world_error),
        "Scale Sweep" => scale_sweep_surfel_samples(world_error),
        "Closed Cavity Shell" => {
            sample_scaled_interactive_field(closed_cavity_field()?, 100.0, world_error)
        }
        "Enclosed Channel" => {
            sample_scaled_interactive_field(enclosed_channel_field()?, 100.0, world_error)
        }
        "Benchmark: Synthetic Sphere (350k)"
        | "Benchmark: Synthetic Cube"
        | "Benchmark: High Overlap"
        | "Benchmark: Large Splats" => {
            build_interactive_fixture(name)
        }
        "Benchmark: 8x Duplicate Overlap" => {
            duplicate_overlap_surfel_samples(world_error)
        }
        _ => Err(format!(
            "{name} is not a geometry-backed Phase 12 qualification fixture"
        )),
    }
}

fn sample_scaled_interactive_field(
    field: FieldProgram,
    scale: f32,
    target_error: f32,
) -> Result<Vec<Surfel>, String> {
    let field = field
        .transformed(Vec3::ZERO, Vec3::ZERO, scale)
        .map_err(|error| format!("interactive fixture transform failed: {error:?}"))?;
    let mut config = SamplerConfig::for_error(target_error);
    config.max_depth = 12;
    config.max_surfels = 350_000;
    config.max_cells = 2_000_000;
    let sampler = AdaptiveSurfelSampler::new(config)
        .map_err(|error| format!("interactive fixture sampler configuration failed: {error:?}"))?;
    let extent = 150.0_f32.max(scale * 1.5);
    let bounds = Aabb::new(
        Vec3::new(-extent, -extent, -extent),
        Vec3::new(extent, extent, extent),
    )
    .map_err(|error| format!("interactive fixture bounds failed: {error:?}"))?;
    let samples = sampler.sample(&field, bounds)
        .map_err(|error| format!("interactive fixture sampling failed: {error:?}"))?;
    if samples.surfels.is_empty() {
        return Err("interactive fixture produced no surfels".to_owned());
    }
    Ok(samples.surfels)
}

fn interactive_fixture_field(name: &str) -> Result<FieldProgram, String> {
    let field = (|| -> Result<FieldProgram, super::implicit::FieldError> {
        match name {
        "Sphere" => FieldProgram::sphere(Vec3::ZERO, 0.92, 1),
        "Rounded Box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.82, 0.65, 0.52),
            0.15,
            2,
        ),
        "Capsule" => FieldProgram::capsule(
            Vec3::new(0.0, -0.55, 0.0),
            Vec3::new(0.0, 0.55, 0.0),
            0.42,
            3,
        ),
        "CSG Composite" => {
            let sphere = FieldProgram::sphere(Vec3::new(-0.25, 0.0, 0.0), 0.75, 1)?;
            let box_field = FieldProgram::rounded_box(
                Vec3::new(0.30, 0.0, 0.0),
                Vec3::new(0.65, 0.60, 0.55),
                0.12,
                2,
            )?;
            let capsule = FieldProgram::capsule(
                Vec3::new(0.0, -0.65, 0.0),
                Vec3::new(0.0, 0.65, 0.0),
                0.28,
                3,
            )?;
            Ok(FieldProgram::union(
                FieldProgram::union(sphere, box_field),
                capsule,
            ))
        }
        "Hard Edge Box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.78, 0.62, 0.48),
            0.0,
            1,
        ),
        "Narrow Bevel Box" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.78, 0.62, 0.48),
            0.025,
            4,
        ),
        "Thin Cross" => {
            let horizontal = FieldProgram::rounded_box(
                Vec3::ZERO,
                Vec3::new(0.82, 0.065, 0.42),
                0.008,
                1,
            )?;
            let vertical = FieldProgram::rounded_box(
                Vec3::ZERO,
                Vec3::new(0.065, 0.82, 0.42),
                0.008,
                2,
            )?;
            Ok(FieldProgram::union(horizontal, vertical))
        }
        "Thin Strip" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.82, 0.025, 0.42),
            0.004,
            2,
        ),
        "Thin Limit Slab" => FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.78, 0.012, 0.40),
            0.0,
            1,
        )?
        .transformed(
            Vec3::new(0.0, 0.003, 0.0),
            Vec3::ZERO,
            1.0,
        ),
        "Thin Rod" => FieldProgram::capsule(
            Vec3::new(-0.72, 0.0, 0.0),
            Vec3::new(0.72, 0.0, 0.0),
            0.035,
            3,
        ),
        "Concave Notch" => {
            let body = FieldProgram::sphere(Vec3::ZERO, 1.0, 1)?;
            let cutter = FieldProgram::capsule(
                Vec3::new(0.0, -0.28, 0.82),
                Vec3::new(0.0, 0.28, 0.82),
                0.32,
                2,
            )?;
            Ok(FieldProgram::difference(body, cutter, 4))
        }
        "Overlap Lobes" => {
            let left = FieldProgram::sphere(Vec3::new(-0.42, 0.0, 0.0), 0.72, 1)?;
            let right = FieldProgram::sphere(Vec3::new(0.42, 0.0, 0.0), 0.72, 2)?;
            Ok(FieldProgram::union(left, right))
        }
        "Depth Scale" => {
            let near = FieldProgram::sphere(Vec3::ZERO, 0.72, 1)?;
            let far = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.88), 0.24, 2)?;
            Ok(FieldProgram::union(near, far))
        }
        "Small Detail" => {
            let body = FieldProgram::sphere(Vec3::ZERO, 0.82, 1)?;
            let detail = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.82), 0.08, 4)?;
            Ok(FieldProgram::union(body, detail))
        }
        "Lighting Material" => {
            let left = FieldProgram::sphere(Vec3::new(-0.34, 0.0, 0.0), 0.68, 1)?;
            let right = FieldProgram::sphere(Vec3::new(0.34, 0.0, 0.0), 0.68, 2)?;
            let upper = FieldProgram::sphere(Vec3::new(0.0, 0.0, 0.34), 0.68, 3)?;
            Ok(FieldProgram::union(FieldProgram::union(left, right), upper))
        }
        _ => unreachable!("fixture name was checked by the caller"),
        }
    })();
    field.map_err(|error| format!("interactive fixture construction failed: {error:?}"))
}

fn benchmark_stress_surfels(name: &str, count: usize) -> Vec<Surfel> {
    const GOLDEN_ANGLE: f32 = 2.399_963_1;
    let mut surfels = Vec::with_capacity(count);

    for index in 0..count {
        let (position, normal, radius, material_id) = match name {
            "Benchmark: Synthetic Sphere (350k)" => {
                let t = (index as f32 + 0.5) / count.max(1) as f32;
                let y = 1.0 - 2.0 * t;
                let ring = (1.0 - y * y).max(0.0).sqrt();
                let angle = index as f32 * GOLDEN_ANGLE;
                let normal = Vec3::new(ring * angle.cos(), y, ring * angle.sin());
                (normal * 150.0, normal, 2.0, 1)
            }
            "Benchmark: Synthetic Cube" => {
                let face = index % 6;
                let sample = index / 6;
                let u = (((sample * 37 % count.max(1)) as f32 / count.max(1) as f32) - 0.5) * 300.0;
                let v = (((sample * 71 % count.max(1)) as f32 / count.max(1) as f32) - 0.5) * 300.0;
                match face {
                    0 => (Vec3::new(150.0, u, v), Vec3::new(1.0, 0.0, 0.0), 2.0, 1),
                    1 => (Vec3::new(-150.0, u, v), Vec3::new(-1.0, 0.0, 0.0), 2.0, 1),
                    2 => (Vec3::new(u, 150.0, v), Vec3::new(0.0, 1.0, 0.0), 2.0, 1),
                    3 => (Vec3::new(u, -150.0, v), Vec3::new(0.0, -1.0, 0.0), 2.0, 1),
                    4 => (Vec3::new(u, v, 150.0), Vec3::new(0.0, 0.0, 1.0), 2.0, 1),
                    _ => (Vec3::new(u, v, -150.0), Vec3::new(0.0, 0.0, -1.0), 2.0, 1),
                }
            }
            "Benchmark: High Overlap" => {
                let group = (index % 64) as f32;
                let angle = group * GOLDEN_ANGLE;
                let position = Vec3::new(
                    (group % 8.0 - 3.5) * 1.5,
                    ((group / 8.0).floor() - 3.5) * 1.5,
                    ((index / 64) % 31) as f32 - 15.0 + angle.sin() * 0.25,
                );
                let normal = position.normalized().unwrap_or(Vec3::new(0.0, 0.0, 1.0));
                (position, normal, 2.0, 1 + (index % 4) as u32)
            }
            "Benchmark: Large Splats" => {
                let t = (index as f32 + 0.5) / count.max(1) as f32;
                let y = 1.0 - 2.0 * t;
                let ring = (1.0 - y * y).max(0.0).sqrt();
                let angle = index as f32 * GOLDEN_ANGLE;
                let normal = Vec3::new(ring * angle.cos(), y, ring * angle.sin());
                (normal * 150.0, normal, 8.0 + (index % 9) as f32, 1)
            }
            _ => unreachable!("stress fixture name was checked by the caller"),
        };

        surfels.push(Surfel {
            position,
            normal,
            radius,
            material_id,
        });
    }

    surfels
}

fn closed_cavity_field() -> Result<FieldProgram, String> {
    let outer = FieldProgram::sphere(Vec3::ZERO, 0.64, 1)
        .map_err(|error| format!("cavity outer field failed: {error:?}"))?;
    let inner = FieldProgram::sphere(Vec3::ZERO, 0.24, 2)
        .map_err(|error| format!("cavity inner field failed: {error:?}"))?;
    Ok(FieldProgram::difference(outer, inner, 2))
}

fn enclosed_channel_field() -> Result<FieldProgram, String> {
    let outer = FieldProgram::sphere(Vec3::ZERO, 0.72, 1)
        .map_err(|error| format!("channel outer field failed: {error:?}"))?;
    let channel = FieldProgram::capsule(
        Vec3::new(-0.28, 0.33, 0.0),
        Vec3::new(0.28, 0.33, 0.0),
        0.09,
        2,
    ).map_err(|error| format!("channel capsule field failed: {error:?}"))?;
    Ok(FieldProgram::difference(outer, channel, 2))
}

fn duplicate_overlap_surfel_samples(target_error: f32) -> Result<Vec<Surfel>, String> {
    let base = independent_overlap_surfel_samples(target_error)?;
    let mut repeated = Vec::with_capacity(base.len() * 8);
    for _ in 0..8 {
        repeated.extend_from_slice(&base);
    }
    Ok(repeated)
}

fn independent_overlap_surfel_samples(target_error: f32) -> Result<Vec<Surfel>, String> {
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error))
        .map_err(|error| format!("overlap fixture sampler failed: {error:?}"))?;
    let layers = [
        (Vec3::ZERO, 0.56, 1),
        (Vec3::new(0.28, 0.0, 0.42), 0.56, 2),
        (Vec3::new(-0.28, 0.0, 0.32), 0.48, 3),
    ];
    let bounds = interactive_bounds(150.0)?;
    let mut surfels = Vec::new();
    for (center, radius, material_id) in layers {
        let field = FieldProgram::sphere(center * 100.0, radius * 100.0, material_id)
            .map_err(|error| format!("overlap layer construction failed: {error:?}"))?;
        let sampled = sampler.sample(&field, bounds)
            .map_err(|error| format!("overlap layer sampling failed: {error:?}"))?;
        surfels.extend(sampled.surfels);
    }
    Ok(surfels)
}

fn procedural_scene_surfel_samples(target_error: f32) -> Result<Vec<Surfel>, String> {
    let sphere = FieldProgram::sphere(Vec3::ZERO, 0.52, 1)
        .map_err(|error| format!("procedural scene sphere failed: {error:?}"))?;
    let rounded_box = FieldProgram::rounded_box(
        Vec3::ZERO,
        Vec3::new(0.48, 0.37, 0.34),
        0.09,
        2,
    ).map_err(|error| format!("procedural scene box failed: {error:?}"))?;
    let capsule = FieldProgram::capsule(
        Vec3::new(-0.34, 0.0, 0.0),
        Vec3::new(0.34, 0.0, 0.0),
        0.21,
        3,
    ).map_err(|error| format!("procedural scene capsule failed: {error:?}"))?;

    let mut group = SceneNode::new(SceneTransform::new(
        Vec3::new(10.0, 8.0, 0.0),
        Vec3::new(0.0, 0.14, 0.0),
        100.0,
    ));
    group.add_child(SceneNode::with_geometry(
        ProceduralGeometry::new(sphere),
        SceneTransform::new(
            Vec3::new(-0.42, 0.0, 0.0),
            Vec3::new(0.0, 0.12, 0.0),
            1.0,
        ),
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
        capsule.transformed(
            Vec3::new(5.0, -28.0, 32.0),
            Vec3::new(0.2, 0.0, 0.31),
            92.0,
        ).map_err(|error| format!("procedural capsule transform failed: {error:?}"))?
    ));

    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error))
        .map_err(|error| format!("procedural scene sampler failed: {error:?}"))?;
    let bounds = interactive_bounds(150.0)?;
    scene.rebuild_surfels(&sampler, bounds)
        .map_err(|error| format!("procedural scene build failed: {error:?}"))?;
    scene.cached_surfels(&sampler, bounds)
        .ok_or_else(|| "procedural scene returned incomplete caches".to_owned())
}

fn scale_sweep_surfel_samples(target_error: f32) -> Result<Vec<Surfel>, String> {
    let levels = [
        (-90.0, 84.0, 1),
        (-30.0, 56.0, 2),
        (30.0, 36.0, 3),
        (90.0, 20.0, 4),
    ];
    let mut group = SceneNode::new(SceneTransform::IDENTITY);
    for (center_x, radius, material_id) in levels {
        let field = FieldProgram::sphere(Vec3::ZERO, radius * 0.5, material_id)
            .map_err(|error| format!("scale sweep sphere failed: {error:?}"))?;
        group.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(field),
            SceneTransform::new(Vec3::new(center_x, 0.0, 0.0), Vec3::ZERO, 1.0),
        ));
    }
    let mut scene = ProceduralScene::new();
    scene.add_root(group);
    let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error))
        .map_err(|error| format!("scale sweep sampler failed: {error:?}"))?;
    let bounds = interactive_bounds(150.0)?;
    scene.rebuild_surfels(&sampler, bounds)
        .map_err(|error| format!("scale sweep build failed: {error:?}"))?;
    scene.cached_surfels(&sampler, bounds)
        .ok_or_else(|| "scale sweep returned incomplete caches".to_owned())
}

fn interactive_bounds(extent: f32) -> Result<Aabb, String> {
    Aabb::new(
        Vec3::new(-extent, -extent, -extent),
        Vec3::new(extent, extent, extent),
    )
    .map_err(|error| format!("interactive bounds are invalid: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::{
        benchmark_stress_surfels, build_surfel_demo_scene_with_config,
        demo_material_table, material_color,
    };
    use crate::types::material::MaterialId;

    #[test]
    fn interactive_scene_catalogue_is_unique_and_includes_phase11_render_fixtures() {
        let catalogue = super::interactive_fixture_names();
        let mut sorted = catalogue.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), catalogue.len());
        assert!(catalogue.contains(&"Default Scene (Teapot + Cube)"));
        assert!(catalogue.contains(&"Coplanar Depth Tie"));
        assert!(catalogue.contains(&"Transparency: Single Layer"));
        assert!(
            catalogue.iter().position(|name| *name == "Transparency: Single Layer").unwrap() < 12,
            "the transparency fixture must remain on the dropdown's first page"
        );
        assert!(catalogue.contains(&"Closed Cavity Shell"));
        assert!(catalogue.contains(&"Enclosed Channel"));
        assert!(catalogue.contains(&"Benchmark: Synthetic Cube"));
        assert!(catalogue.contains(&"Benchmark: High Overlap"));
        assert!(catalogue.contains(&"Benchmark: Large Splats"));
        assert!(catalogue.contains(&"Benchmark: Synthetic Sphere (350k)"));
        assert!(catalogue.contains(&"Benchmark: 8x Duplicate Overlap"));
        assert!(!catalogue.contains(&"Field Object: Sphere"));
        assert!(!catalogue.contains(&"Field Object: Rounded Box"));
        assert!(!catalogue.contains(&"Field Object: Capsule"));
    }

    #[test]
    fn synthetic_benchmark_fixtures_have_valid_geometry_and_requested_counts() {
        for name in [
            "Benchmark: Synthetic Sphere (350k)",
            "Benchmark: Synthetic Cube",
            "Benchmark: High Overlap",
            "Benchmark: Large Splats",
        ] {
            let samples = benchmark_stress_surfels(name, 256);
            assert_eq!(samples.len(), 256, "{name}");
            assert!(samples.iter().all(|surfel| {
                surfel.position.x.is_finite()
                    && surfel.position.y.is_finite()
                    && surfel.position.z.is_finite()
                    && surfel.normal.normalized().is_some()
                    && surfel.radius.is_finite()
                    && surfel.radius > 0.0
            }), "{name} contains invalid surfels");
        }
    }

    #[test]
    fn material_palette_is_stable_and_opaque() {
        let table = demo_material_table();
        assert_eq!(table.as_slice().len(), 5);
        for material_id in 1..=4 {
            let id = MaterialId(material_id);
            let material = table.get(id).expect("palette ID must be stable");
            let color = material_color(material_id);
            assert!(color.iter().all(|channel| channel.is_finite()));
            assert_eq!(color[3], 1.0);
            assert!(color[..3].iter().all(|channel| (0.0..=1.0).contains(channel)));
            assert_eq!(table.resolve(id).base_color(), [color[0], color[1], color[2]]);
            assert!((0.0..=1.0).contains(&table.resolve(id).roughness()));
            assert!((0.0..=1.0).contains(&table.resolve(id).metallic()));
            assert!((0.0..=1.0).contains(&table.resolve(id).specular()));
        }
        assert_eq!(material_color(u32::MAX), [0.88, 0.90, 0.94, 1.0]);
        assert_eq!(table.resolve(MaterialId(2)).metallic(), 0.0);
        assert!(table.resolve(MaterialId(3)).metallic() > 0.9);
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
