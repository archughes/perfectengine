use std::collections::BTreeSet;

use super::implicit::{FieldError, FieldProgram, FieldSample, Vec3};

/// Empirical footprint correction for the legacy square-splat renderer.
/// Calibrated against sphere, rounded-box, and capsule CPU renders at 512×512.
pub const LEGACY_PIXEL_FOOTPRINT_SCALE: f32 = 0.65;

const EDGE_INDICES: [(usize, usize); 12] = [
    (0, 1), (2, 3), (4, 5), (6, 7),
    (0, 2), (1, 3), (4, 6), (5, 7),
    (0, 4), (1, 5), (2, 6), (3, 7),
];

/// Object-local axis-aligned bounds used to limit adaptive field sampling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Result<Self, SamplingError> {
        let finite = min.x.is_finite() && min.y.is_finite() && min.z.is_finite()
            && max.x.is_finite() && max.y.is_finite() && max.z.is_finite();
        if !finite || min.x >= max.x || min.y >= max.y || min.z >= max.z {
            return Err(SamplingError::InvalidBounds);
        }
        let extent = max - min;
        if !extent.x.is_finite() || !extent.y.is_finite() || !extent.z.is_finite()
            || !extent.length().is_finite()
        {
            return Err(SamplingError::InvalidBounds);
        }
        Ok(Self { min, max })
    }

    fn center(self) -> Vec3 {
        self.min + self.extent() * 0.5
    }

    fn extent(self) -> Vec3 {
        self.max - self.min
    }

    fn diagonal(self) -> f32 {
        self.extent().length()
    }

    fn clamp(self, point: Vec3) -> Vec3 {
        Vec3::new(
            point.x.clamp(self.min.x, self.max.x),
            point.y.clamp(self.min.y, self.max.y),
            point.z.clamp(self.min.z, self.max.z),
        )
    }

    fn children(self) -> [Self; 8] {
        let center = self.center();
        let mut children = [self; 8];
        let mut index = 0;

        // Fixed z/y/x traversal order makes output reproducible.
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let min = Vec3::new(
                        if x == 0 { self.min.x } else { center.x },
                        if y == 0 { self.min.y } else { center.y },
                        if z == 0 { self.min.z } else { center.z },
                    );
                    let max = Vec3::new(
                        if x == 0 { center.x } else { self.max.x },
                        if y == 0 { center.y } else { self.max.y },
                        if z == 0 { center.z } else { self.max.z },
                    );
                    children[index] = Self { min, max };
                    index += 1;
                }
            }
        }
        children
    }

    fn corners(self) -> [Vec3; 8] {
        let min = self.min;
        let max = self.max;
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
        ]
    }
}

/// Controls the maximum cell size and the bounded work performed by the sampler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SamplerConfig {
    /// Maximum diagonal of a retained leaf cell, in object-space units.
    pub target_error: f32,
    /// Maximum octree subdivision depth.
    pub max_depth: u8,
    /// Hard limit on emitted, deduplicated surfels.
    pub max_surfels: usize,
    /// Hard limit on visited octree cells.
    pub max_cells: usize,
    /// Central-difference offset used to estimate surfel normals.
    pub normal_epsilon: f32,
}

impl SamplerConfig {
    pub fn for_error(target_error: f32) -> Self {
        Self {
            target_error,
            max_depth: 12,
            max_surfels: 1_000_000,
            max_cells: 5_000_000,
            normal_epsilon: (target_error * 0.01).max(1.0e-5),
        }
    }

    /// Builds a world-space sampler from a maximum projected leaf diagonal.
    ///
    /// max_pixels_per_world_unit must be the maximum projection scale over
    /// the entire object depth range, not merely the scale at its center. This
    /// keeps the leaf-cell diagonal within max_leaf_diagonal_pixels under
    /// the supplied projection bound.
    pub fn for_screen_error(
        max_leaf_diagonal_pixels: f32,
        max_pixels_per_world_unit: f32,
    ) -> Result<Self, SamplingError> {
        if !max_leaf_diagonal_pixels.is_finite()
            || max_leaf_diagonal_pixels <= 0.0
            || !max_pixels_per_world_unit.is_finite()
            || max_pixels_per_world_unit <= 0.0
        {
            return Err(SamplingError::InvalidScreenSpaceConfiguration);
        }

        let target_error = max_leaf_diagonal_pixels / max_pixels_per_world_unit;
        if !target_error.is_finite() || target_error <= 0.0 {
            return Err(SamplingError::InvalidScreenSpaceConfiguration);
        }

        Ok(Self::for_error(target_error))
    }

    fn validate(self) -> Result<Self, SamplingError> {
        if !self.target_error.is_finite() || self.target_error <= 0.0 {
            return Err(SamplingError::InvalidTargetError);
        }
        if self.max_depth == 0 || self.max_depth > 20 {
            return Err(SamplingError::InvalidMaxDepth);
        }
        if self.max_surfels == 0 {
            return Err(SamplingError::InvalidMaxSurfels);
        }
        if self.max_cells == 0 {
            return Err(SamplingError::InvalidMaxCells);
        }
        if !self.normal_epsilon.is_finite() || self.normal_epsilon <= 0.0 {
            return Err(SamplingError::InvalidNormalEpsilon);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surfel {
    pub position: Vec3,
    pub normal: Vec3,
    /// Approximate local support radius; not a collision radius.
    pub radius: f32,
    pub material_id: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SamplingResult {
    pub surfels: Vec<Surfel>,
    pub visited_cells: usize,
    pub rejected_cells: usize,
    pub leaf_cells: usize,
    /// Largest diagonal among retained leaf cells.
    pub maximum_cell_diagonal: f32,
    /// Largest absolute field value at an emitted surfel position.
    pub maximum_surface_residual: f32,
}

impl SamplingResult {
    /// Converts sampled geometry to calibrated legacy square splats.
    ///
    /// The legacy renderer has no normal or material system, so normals are
    /// intentionally discarded and callers provide the material-to-RGBA map.
    /// The surfel diameter is multiplied by the empirical legacy footprint scale.
    pub fn to_pixels<F>(
        &self,
        object_id: u32,
        material_color: F,
    ) -> Vec<crate::types::pixel::Pixel>
    where
        F: FnMut(u32) -> [f32; 4],
    {
        self.to_pixels_with_footprint_scale(
            object_id,
            LEGACY_PIXEL_FOOTPRINT_SCALE,
            material_color,
        )
        .expect("the built-in legacy footprint scale is valid")
    }

    /// Converts surfels with an explicit multiplier for controlled comparisons.
    ///
    /// A scale of 1.0 uses the uncorrected surfel diameter. The production adapter
    /// uses the calibrated default because the legacy renderer rasterizes each
    /// sample as a screen-aligned square rather than an oriented disk.
    pub fn to_pixels_with_footprint_scale<F>(
        &self,
        object_id: u32,
        footprint_scale: f32,
        mut material_color: F,
    ) -> Result<Vec<crate::types::pixel::Pixel>, SamplingError>
    where
        F: FnMut(u32) -> [f32; 4],
    {
        if !footprint_scale.is_finite() || footprint_scale <= 0.0 {
            return Err(SamplingError::InvalidFootprintScale);
        }

        Ok(self
            .surfels
            .iter()
            .map(|surfel| {
                let [r, g, b, a] = material_color(surfel.material_id);
                crate::types::pixel::Pixel {
                    id: object_id,
                    x: surfel.position.x,
                    y: surfel.position.y,
                    z: surfel.position.z,
                    r,
                    g,
                    b,
                    a,
                    size_factor: surfel.radius * 2.0 * footprint_scale,
                }
            })
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SamplingError {
    InvalidBounds,
    InvalidTargetError,
    InvalidMaxDepth,
    InvalidMaxSurfels,
    InvalidMaxCells,
    InvalidNormalEpsilon,
    InvalidScreenSpaceConfiguration,
    InvalidFootprintScale,
    InvalidFieldSample,
    MaxDepthExceeded {
        depth: u8,
        cell_diagonal: f32,
        target_error: f32,
    },
    SurfelBudgetExceeded {
        limit: usize,
    },
    CellBudgetExceeded {
        limit: usize,
    },
    CoordinateRangeExceeded,
    Field(FieldError),
}

impl From<FieldError> for SamplingError {
    fn from(value: FieldError) -> Self {
        Self::Field(value)
    }
}

pub struct AdaptiveSurfelSampler {
    config: SamplerConfig,
}

impl AdaptiveSurfelSampler {
    pub fn config(&self) -> SamplerConfig {
        self.config
    }

    pub fn new(config: SamplerConfig) -> Result<Self, SamplingError> {
        Ok(Self {
            config: config.validate()?,
        })
    }

    pub fn sample(
        &self,
        field: &FieldProgram,
        bounds: Aabb,
    ) -> Result<SamplingResult, SamplingError> {
        // Revalidate public AABB fields in case callers constructed the struct directly.
        let bounds = Aabb::new(bounds.min, bounds.max)?;
        let mut state = SamplingState {
            field,
            config: self.config,
            bounds_min: bounds.min,
            surfels: Vec::new(),
            occupied_bins: BTreeSet::new(),
            visited_cells: 0,
            rejected_cells: 0,
            leaf_cells: 0,
            maximum_cell_diagonal: 0.0,
            maximum_surface_residual: 0.0,
        };

        state.visit(bounds, 0)?;
        Ok(SamplingResult {
            surfels: state.surfels,
            visited_cells: state.visited_cells,
            rejected_cells: state.rejected_cells,
            leaf_cells: state.leaf_cells,
            maximum_cell_diagonal: state.maximum_cell_diagonal,
            maximum_surface_residual: state.maximum_surface_residual,
        })
    }
}

struct SamplingState<'a> {
    field: &'a FieldProgram,
    config: SamplerConfig,
    bounds_min: Vec3,
    surfels: Vec<Surfel>,
    // A tree set provides stable deduplication without making output order depend on hashing.
    occupied_bins: BTreeSet<(i64, i64, i64)>,
    visited_cells: usize,
    rejected_cells: usize,
    leaf_cells: usize,
    maximum_cell_diagonal: f32,
    maximum_surface_residual: f32,
}

impl SamplingState<'_> {
    fn sample_field(&self, position: Vec3) -> Result<FieldSample, SamplingError> {
        let sample = self.field.sample(position)?;
        if !sample.value.is_finite()
            || !sample.lipschitz_bound.is_finite()
            || sample.lipschitz_bound <= 0.0
        {
            return Err(SamplingError::InvalidFieldSample);
        }
        Ok(sample)
    }

    fn visit(&mut self, cell: Aabb, depth: u8) -> Result<(), SamplingError> {
        self.visited_cells += 1;
        if self.visited_cells > self.config.max_cells {
            return Err(SamplingError::CellBudgetExceeded {
                limit: self.config.max_cells,
            });
        }

        let center = cell.center();
        let center_sample = self.sample_field(center)?;
        let conservative_radius = 0.5 * cell.diagonal() * center_sample.lipschitz_bound;

        // The Lipschitz bound proves that the zero set cannot cross this cell.
        if center_sample.value.abs() > conservative_radius {
            self.rejected_cells += 1;
            return Ok(());
        }

        let diagonal = cell.diagonal();
        if diagonal > self.config.target_error {
            if depth >= self.config.max_depth {
                return Err(SamplingError::MaxDepthExceeded {
                    depth,
                    cell_diagonal: diagonal,
                    target_error: self.config.target_error,
                });
            }
            let children = cell.children();
            for child in children {
                self.visit(child, depth + 1)?;
            }
            return Ok(());
        }

        self.leaf_cells += 1;
        self.maximum_cell_diagonal = self.maximum_cell_diagonal.max(diagonal);
        self.sample_leaf(cell, diagonal)
    }

    fn sample_leaf(&mut self, cell: Aabb, diagonal: f32) -> Result<(), SamplingError> {
        let corners = cell.corners();
        let mut values = [0.0_f32; 8];
        for (index, corner) in corners.iter().enumerate() {
            values[index] = self.sample_field(*corner)?.value;
        }

        let mut intersections = Vec::with_capacity(4);
        for (a, b) in EDGE_INDICES.iter().copied() {
            let value_a = values[a];
            let value_b = values[b];
            if value_a == 0.0 {
                intersections.push(corners[a]);
            } else if value_b == 0.0 {
                intersections.push(corners[b]);
            } else if (value_a < 0.0) != (value_b < 0.0) {
                intersections.push(self.refine_edge(corners[a], corners[b], value_a)?);
            }
        }

        if intersections.is_empty() {
            // A small closed component or tangential contact can lie wholly inside
            // a cell without changing any corner signs. Try deterministic interior
            // seeds and project them toward the zero set.
            for seed in self.projection_seeds(cell).iter().copied() {
                if let Some(position) = self.project_to_surface(seed, cell)? {
                    self.emit_surfel(position, 0.5 * diagonal)?;
                    break;
                }
            }
        } else {
            for position in intersections.iter().copied() {
                self.emit_surfel(position, 0.5 * diagonal)?;
            }

            // Edge crossings alone leave broad parts of each leaf supported only
            // by disks centered on its boundary. Project the leaf center as an
            // additional coverage sample only when the nearest edge sample's
            // support disk does not already cover the projected center.
            if let Some(center_sample) = self.project_to_surface(cell.center(), cell)? {
                let nearest_edge_sample = intersections
                    .iter()
                    .map(|point| (*point - center_sample).length())
                    .fold(f32::INFINITY, f32::min);

                if nearest_edge_sample > 0.5 * diagonal {
                    self.emit_surfel(center_sample, 0.5 * diagonal)?;
                }
            }
        }
        Ok(())
    }

    fn refine_edge(
        &self,
        mut low: Vec3,
        mut high: Vec3,
        low_value: f32,
    ) -> Result<Vec3, SamplingError> {
        let low_inside = low_value < 0.0;
        // Fixed iteration count and edge order keep output deterministic.
        for _ in 0..20 {
            let middle = (low + high) * 0.5;
            let value = self.sample_field(middle)?.value;
            if (value < 0.0) == low_inside {
                low = middle;
            } else {
                high = middle;
            }
        }
        Ok((low + high) * 0.5)
    }

    fn projection_seeds(&self, cell: Aabb) -> [Vec3; 7] {
        let center = cell.center();
        let extent = cell.extent() * 0.5;
        [
            center,
            center + Vec3::new(extent.x, 0.0, 0.0),
            center - Vec3::new(extent.x, 0.0, 0.0),
            center + Vec3::new(0.0, extent.y, 0.0),
            center - Vec3::new(0.0, extent.y, 0.0),
            center + Vec3::new(0.0, 0.0, extent.z),
            center - Vec3::new(0.0, 0.0, extent.z),
        ]
    }

    fn project_to_surface(
        &self,
        seed: Vec3,
        cell: Aabb,
    ) -> Result<Option<Vec3>, SamplingError> {
        let residual_tolerance = (self.config.target_error * 1.0e-4).max(1.0e-6);
        let mut position = seed;

        for _ in 0..12 {
            let sample = self.sample_field(position)?;
            if sample.value.abs() <= residual_tolerance {
                return Ok(Some(position));
            }

            let Some(normal) = self.field.normal(position, self.config.normal_epsilon)? else {
                return Ok(None);
            };
            // This is a projection heuristic, not a distance guarantee for arbitrary fields.
            position = cell.clamp(position - normal * sample.value);
        }

        let residual = self.sample_field(position)?.value.abs();
        if residual <= residual_tolerance {
            Ok(Some(position))
        } else {
            Ok(None)
        }
    }

    fn emit_surfel(&mut self, position: Vec3, radius: f32) -> Result<(), SamplingError> {
        let sample = self.sample_field(position)?;
        let Some(normal) = self.field.normal(position, self.config.normal_epsilon)? else {
            return Ok(());
        };

        let bin_width = self.config.target_error * 0.25;
        let bin = (
            quantize(position.x, self.bounds_min.x, bin_width)?,
            quantize(position.y, self.bounds_min.y, bin_width)?,
            quantize(position.z, self.bounds_min.z, bin_width)?,
        );
        if !self.occupied_bins.insert(bin) {
            return Ok(());
        }

        if self.surfels.len() >= self.config.max_surfels {
            return Err(SamplingError::SurfelBudgetExceeded {
                limit: self.config.max_surfels,
            });
        }

        self.maximum_surface_residual =
            self.maximum_surface_residual.max(sample.value.abs());
        self.surfels.push(Surfel {
            position,
            normal,
            radius,
            material_id: sample.material_id,
        });
        Ok(())
    }

}

fn quantize(value: f32, origin: f32, bin_width: f32) -> Result<i64, SamplingError> {
    let coordinate = ((value - origin) / bin_width).floor();
    if !coordinate.is_finite() || coordinate < 0.0 || coordinate > i64::MAX as f32 {
        return Err(SamplingError::CoordinateRangeExceeded);
    }
    Ok(coordinate as i64)
}

#[cfg(test)]
mod tests {
    use super::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingError, LEGACY_PIXEL_FOOTPRINT_SCALE};
    use crate::geometry::implicit::{FieldProgram, Vec3};

    fn bounds(radius: f32) -> Aabb {
        Aabb::new(
            Vec3::new(-radius, -radius, -radius),
            Vec3::new(radius, radius, radius),
        )
        .unwrap()
    }

    fn sampler(target_error: f32) -> AdaptiveSurfelSampler {
        AdaptiveSurfelSampler::new(SamplerConfig::for_error(target_error)).unwrap()
    }

    fn assert_surface_samples(field: &FieldProgram, surfels: &[super::Surfel], tolerance: f32) {
        assert!(!surfels.is_empty(), "sampler returned no surfels");
        for surfel in surfels {
            let residual = field.sample(surfel.position).unwrap().value.abs();
            assert!(residual <= tolerance, "surface residual {residual} exceeded {tolerance}");
            let normal_length = surfel.normal.length();
            assert!((normal_length - 1.0).abs() <= 1.0e-3);
            assert!(surfel.radius > 0.0);
        }
    }


    fn fibonacci_directions(count: usize) -> Vec<Vec3> {
        let golden_angle = 2.399_963_1_f32;
        (0..count)
            .map(|index| {
                let fraction = (index as f32 + 0.5) / count as f32;
                let y = 1.0 - 2.0 * fraction;
                let radial = (1.0 - y * y).max(0.0).sqrt();
                let angle = golden_angle * index as f32;
                Vec3::new(radial * angle.cos(), y, radial * angle.sin())
            })
            .collect()
    }

    fn nearest_surfel_distance(point: Vec3, surfels: &[super::Surfel]) -> f32 {
        surfels
            .iter()
            .map(|surfel| (surfel.position - point).length())
            .fold(f32::INFINITY, f32::min)
    }

    fn assert_reference_coverage(
        label: &str,
        references: &[Vec3],
        surfels: &[super::Surfel],
        maximum_distance: f32,
    ) {
        assert!(!references.is_empty(), "{label}: no reference points");
        for point in references {
            let nearest = nearest_surfel_distance(*point, surfels);
            assert!(
                nearest <= maximum_distance,
                "{label}: reference point {:?} is {nearest} from its nearest surfel (limit {maximum_distance})",
                point
            );
        }
    }

    #[test]
    fn screen_space_error_converts_using_the_maximum_projection_scale() {
        let config = SamplerConfig::for_screen_error(0.5, 2.0).unwrap();
        assert!((config.target_error - 0.25).abs() <= f32::EPSILON);
        assert!((config.normal_epsilon - 0.0025).abs() <= f32::EPSILON);
    }

    #[test]
    fn screen_space_error_rejects_invalid_and_unrepresentable_inputs() {
        for (pixel_error, projection_scale) in [
            (0.0, 1.0),
            (1.0, 0.0),
            (f32::NAN, 1.0),
            (1.0, f32::INFINITY),
            (f32::MAX, f32::MIN_POSITIVE),
        ] {
            assert!(matches!(
                SamplerConfig::for_screen_error(pixel_error, projection_scale),
                Err(SamplingError::InvalidScreenSpaceConfiguration)
            ));
        }
    }

    #[test]
    fn legacy_pixel_adapter_preserves_position_color_and_support_size() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 17).unwrap();
        let result = sampler(0.25).sample(&sphere, bounds(1.5)).unwrap();
        let pixels = result.to_pixels(42, |material| {
            assert_eq!(material, 17);
            [0.1, 0.2, 0.3, 0.4]
        });

        assert_eq!(pixels.len(), result.surfels.len());
        for (pixel, surfel) in pixels.iter().zip(result.surfels.iter()) {
            assert_eq!(pixel.id, 42);
            assert_eq!((pixel.x, pixel.y, pixel.z),
                (surfel.position.x, surfel.position.y, surfel.position.z));
            assert_eq!((pixel.r, pixel.g, pixel.b, pixel.a), (0.1, 0.2, 0.3, 0.4));
            assert_eq!(pixel.size_factor, surfel.radius * 2.0 * LEGACY_PIXEL_FOOTPRINT_SCALE);
        }
    }

    #[test]
    fn explicit_pixel_footprint_scale_is_applied_and_validated() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 17).unwrap();
        let result = sampler(0.25).sample(&sphere, bounds(1.5)).unwrap();
        let pixels = result
            .to_pixels_with_footprint_scale(42, 1.0, |_| [1.0, 1.0, 1.0, 1.0])
            .unwrap();

        for (pixel, surfel) in pixels.iter().zip(result.surfels.iter()) {
            assert_eq!(pixel.size_factor, surfel.radius * 2.0);
        }

        for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                result.to_pixels_with_footprint_scale(42, invalid, |_| [1.0; 4]),
                Err(SamplingError::InvalidFootprintScale)
            ));
        }
    }

    #[test]
    fn sphere_sampling_is_surface_bounded_and_has_outward_normals() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 7).unwrap();
        let result = sampler(0.25).sample(&sphere, bounds(1.5)).unwrap();

        assert_surface_samples(&sphere, &result.surfels, 2.0e-5);
        assert!(result.maximum_cell_diagonal <= 0.25);
        assert!(result.rejected_cells > 0);
        assert!(result.visited_cells <= 5_000_000);
        for surfel in &result.surfels {
            assert!(surfel.position.dot(surfel.normal) > 0.9);
            assert_eq!(surfel.material_id, 7);
        }
    }

    #[test]
    fn sphere_samples_cover_a_deterministic_direction_set() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 1).unwrap();
        let target_error = 0.25;
        let result = sampler(target_error)
            .sample(&sphere, bounds(1.5))
            .unwrap();

        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    if x == 0 && y == 0 && z == 0 {
                        continue;
                    }
                    let direction = Vec3::new(x as f32, y as f32, z as f32)
                        .normalized()
                        .unwrap();
                    let surface_point = direction;
                    let nearest = result
                        .surfels
                        .iter()
                        .map(|surfel| (surfel.position - surface_point).length())
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        nearest <= target_error * 1.5,
                        "sphere surface point {:?} is {nearest} from its nearest surfel",
                        surface_point
                    );
                }
            }
        }
    }

    #[test]
    fn sphere_sampling_is_deterministic() {
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 2).unwrap();
        let sampler = sampler(0.3);
        let a = sampler.sample(&sphere, bounds(1.5)).unwrap();
        let b = sampler.sample(&sphere, bounds(1.5)).unwrap();

        assert_eq!(a, b);
    }

    #[test]
    fn rounded_box_sampling_tracks_rounded_surface() {
        let rounded_box = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.8, 0.6, 0.5),
            0.15,
            3,
        )
        .unwrap();
        let result = sampler(0.25)
            .sample(&rounded_box, bounds(1.2))
            .unwrap();

        assert_surface_samples(&rounded_box, &result.surfels, 2.0e-5);
        assert!(result.surfels.iter().any(|s| s.normal.x.abs() > 0.95));
        assert!(result.surfels.iter().any(|s| s.normal.y.abs() > 0.95));
    }

    #[test]
    fn rounded_box_face_has_interior_surfel_coverage() {
        let target_error = 0.25;
        let field = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 1.0),
            0.0,
            3,
        )
        .unwrap();
        let result = sampler(target_error)
            .sample(
                &field,
                Aabb::new(
                    Vec3::new(-1.5, -1.5, -1.5),
                    Vec3::new(1.5, 1.5, 1.5),
                )
                .unwrap(),
            )
            .unwrap();

        let mut references = Vec::new();
        for y in -8..=8 {
            for z in -8..=8 {
                references.push(Vec3::new(1.0, y as f32 * 0.1, z as f32 * 0.1));
            }
        }

        assert_reference_coverage(
            "rounded-box flat face",
            &references,
            &result.surfels,
            target_error * 1.5,
        );
    }

    #[test]
    fn capsule_sampling_tracks_curved_surface() {
        let capsule = FieldProgram::capsule(
            Vec3::new(0.0, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
            0.4,
            9,
        )
        .unwrap();
        let result = sampler(0.2)
            .sample(&capsule, bounds(1.0))
            .unwrap();

        assert_surface_samples(&capsule, &result.surfels, 2.0e-5);
        assert!(result.surfels.iter().all(|s| s.material_id == 9));
    }


    #[test]
    fn rounded_box_surfel_normals_point_outward() {
        let field = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.8, 0.6, 0.5),
            0.15,
            3,
        ).unwrap();
        let result = sampler(0.25).sample(&field, bounds(1.2)).unwrap();
        for surfel in &result.surfels {
            assert!(
                surfel.position.dot(surfel.normal) > 0.25,
                "rounded-box normal points inward or tangentially: {:?} at {:?}",
                surfel.normal,
                surfel.position
            );
        }
    }

    #[test]
    fn capsule_surfel_normals_point_away_from_the_segment_axis() {
        let lower = -0.5_f32;
        let upper = 0.5_f32;
        let field = FieldProgram::capsule(
            Vec3::new(0.0, lower, 0.0),
            Vec3::new(0.0, upper, 0.0),
            0.4,
            9,
        ).unwrap();
        let result = sampler(0.2).sample(&field, bounds(1.0)).unwrap();
        for surfel in &result.surfels {
            let axis_y = surfel.position.y.clamp(lower, upper);
            let radial = Vec3::new(surfel.position.x, surfel.position.y - axis_y, surfel.position.z);
            assert!(
                radial.dot(surfel.normal) > 0.35 * radial.length(),
                "capsule normal is not outward from segment axis"
            );
        }
    }

    #[test]
    fn csg_surfel_normals_follow_the_active_boolean_surface() {
        let left_center = Vec3::new(-0.48, 0.0, 0.0);
        let right_center = Vec3::new(0.48, 0.0, 0.0);
        let radius = 0.22;
        let left = FieldProgram::sphere(left_center, radius, 11).unwrap();
        let right = FieldProgram::sphere(right_center, radius, 22).unwrap();
        let union = FieldProgram::union(left, right);
        let union_result = sampler(0.12).sample(&union, bounds(1.0)).unwrap();

        for surfel in &union_result.surfels {
            let left_radial = surfel.position - left_center;
            let right_radial = surfel.position - right_center;
            let radial = if surfel.material_id == 11 { left_radial } else { right_radial };
            assert!(radial.dot(surfel.normal) > 0.3 * radial.length());
        }

        let intersection_left = FieldProgram::sphere(
            Vec3::new(-0.25, 0.0, 0.0), 0.55, 41
        ).unwrap();
        let intersection_right = FieldProgram::sphere(
            Vec3::new(0.25, 0.0, 0.0), 0.55, 42
        ).unwrap();
        let intersection = FieldProgram::intersection(intersection_left, intersection_right);
        let intersection_result = sampler(0.10).sample(&intersection, bounds(1.0)).unwrap();
        for surfel in &intersection_result.surfels {
            let center = if surfel.material_id == 41 {
                Vec3::new(-0.25, 0.0, 0.0)
            } else {
                Vec3::new(0.25, 0.0, 0.0)
            };
            let radial = surfel.position - center;
            assert!(
                radial.dot(surfel.normal) > 0.25 * radial.length(),
                "intersection boundary normal must point outward from its active sphere"
            );
        }

        let outer = FieldProgram::sphere(Vec3::ZERO, 0.50, 51).unwrap();
        let inner = FieldProgram::sphere(Vec3::ZERO, 0.47, 52).unwrap();
        let shell = FieldProgram::difference(outer, inner, 99);
        let shell_result = sampler(0.08).sample(&shell, bounds(0.8)).unwrap();
        let mut inner_count = 0usize;
        let mut outer_count = 0usize;

        for surfel in &shell_result.surfels {
            let radial = surfel.position.normalized().unwrap();
            let alignment = radial.dot(surfel.normal);
            if surfel.material_id == 99 {
                inner_count += 1;
                assert!(alignment < -0.8, "cut-surface normal must point into the cavity");
            } else {
                outer_count += 1;
                assert!(alignment > 0.8, "outer-shell normal must point outward");
            }
        }
        assert!(inner_count > 0 && outer_count > 0);
    }

    #[test]
    fn invalid_configuration_and_insufficient_depth_are_reported() {
        assert!(matches!(
            AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.0)),
            Err(SamplingError::InvalidTargetError)
        ));

        let mut config = SamplerConfig::for_error(0.01);
        config.max_depth = 1;
        let sampler = AdaptiveSurfelSampler::new(config).unwrap();
        let sphere = FieldProgram::sphere(Vec3::ZERO, 1.0, 0).unwrap();
        assert!(matches!(
            sampler.sample(&sphere, bounds(2.0)),
            Err(SamplingError::MaxDepthExceeded { .. })
        ));
    }

    #[test]
    fn disconnected_union_preserves_and_covers_both_components() {
        let left_center = Vec3::new(-0.48, 0.0, 0.0);
        let right_center = Vec3::new(0.48, 0.0, 0.0);
        let radius = 0.22;
        let left = FieldProgram::sphere(left_center, radius, 11).unwrap();
        let right = FieldProgram::sphere(right_center, radius, 22).unwrap();
        let field = FieldProgram::union(left, right);
        let target_error = 0.12;
        let result = sampler(target_error).sample(&field, bounds(1.0)).unwrap();

        assert_surface_samples(&field, &result.surfels, 2.0e-5);
        assert!(result.surfels.iter().any(|surfel| surfel.material_id == 11));
        assert!(result.surfels.iter().any(|surfel| surfel.material_id == 22));

        let mut references = Vec::new();
        for direction in fibonacci_directions(128) {
            references.push(left_center + direction * radius);
            references.push(right_center + direction * radius);
        }
        assert_reference_coverage(
            "disconnected union",
            &references,
            &result.surfels,
            target_error * 1.5,
        );
    }

    #[test]
    fn thin_capsule_is_not_lost_during_adaptive_subdivision() {
        let radius = 0.035;
        let field = FieldProgram::capsule(
            Vec3::new(0.0, -0.6, 0.0),
            Vec3::new(0.0, 0.6, 0.0),
            radius,
            31,
        )
        .unwrap();
        let target_error = 0.06;
        let result = sampler(target_error).sample(&field, bounds(0.8)).unwrap();

        assert_surface_samples(&field, &result.surfels, 2.0e-5);
        assert!(result.surfels.iter().all(|surfel| surfel.material_id == 31));

        let mut references = Vec::new();
        for y in [-0.5_f32, -0.25, 0.0, 0.25, 0.5] {
            for index in 0..32 {
                let angle = std::f32::consts::TAU * index as f32 / 32.0;
                references.push(Vec3::new(radius * angle.cos(), y, radius * angle.sin()));
            }
        }
        assert_reference_coverage(
            "thin capsule",
            &references,
            &result.surfels,
            target_error * 1.5,
        );
    }

    #[test]
    fn csg_intersection_covers_both_contributing_surface_patches() {
        let left_center = Vec3::new(-0.25, 0.0, 0.0);
        let right_center = Vec3::new(0.25, 0.0, 0.0);
        let radius = 0.55;
        let left = FieldProgram::sphere(left_center, radius, 41).unwrap();
        let right = FieldProgram::sphere(right_center, radius, 42).unwrap();
        let field = FieldProgram::intersection(left, right);
        let target_error = 0.10;
        let result = sampler(target_error).sample(&field, bounds(1.0)).unwrap();

        assert_surface_samples(&field, &result.surfels, 2.0e-5);
        assert!(result.surfels.iter().any(|surfel| surfel.material_id == 41));
        assert!(result.surfels.iter().any(|surfel| surfel.material_id == 42));

        let mut references = Vec::new();
        for direction in fibonacci_directions(256) {
            let left_point = left_center + direction * radius;
            if (left_point - right_center).length() <= radius {
                references.push(left_point);
            }

            let right_point = right_center + direction * radius;
            if (right_point - left_center).length() <= radius {
                references.push(right_point);
            }
        }
        assert_reference_coverage(
            "CSG intersection",
            &references,
            &result.surfels,
            target_error * 1.5,
        );
    }

    #[test]
    fn thin_subtractive_shell_retains_inner_and_outer_surfaces() {
        // Keep the wall thin relative to the sampler's target error, but use a
        // coarser test fixture than the original production-scale stress case.
        let outer_radius = 0.50;
        let inner_radius = 0.455;
        let boundary_radius = 0.5 * (outer_radius + inner_radius);
        let outer = FieldProgram::sphere(Vec3::ZERO, outer_radius, 51).unwrap();
        let inner = FieldProgram::sphere(Vec3::ZERO, inner_radius, 52).unwrap();
        let shell = FieldProgram::difference(outer, inner, 99);
        let target_error = 0.12;
        let result = sampler(target_error).sample(&shell, bounds(0.8)).unwrap();

        assert_surface_samples(&shell, &result.surfels, 2.0e-5);
        let inner_surface_count = result
            .surfels
            .iter()
            .filter(|surfel| surfel.position.length() < boundary_radius)
            .count();
        let outer_surface_count = result
            .surfels
            .iter()
            .filter(|surfel| surfel.position.length() > boundary_radius)
            .count();
        assert!(inner_surface_count > 0, "inner shell surface was missed");
        assert!(outer_surface_count > 0, "outer shell surface was missed");

        let mut references = Vec::new();
        for direction in fibonacci_directions(64) {
            references.push(direction * inner_radius);
            references.push(direction * outer_radius);
        }
        assert_reference_coverage(
            "thin subtractive shell",
            &references,
            &result.surfels,
            target_error * 1.5,
        );
    }

}
