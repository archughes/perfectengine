use super::{
    implicit::{FieldError, FieldProgram, Vec3},
    sampling::Aabb,
};

/// Uniformly sampled scalar field over a bounded 3D domain.
///
/// Primitive fields can be exact SDFs, while CSG fields may only be approximate
/// signed distances. The grid preserves the source scalar values at lattice
/// nodes and uses trilinear interpolation between them.
pub struct SampledSdf {
    bounds: Aabb,
    resolution: [usize; 3],
    values: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampledSdfError {
    InvalidBounds,
    InvalidResolution,
    SampleCountOverflow,
    AllocationFailed,
    InvalidFieldValue,
    Field(FieldError),
}

impl From<FieldError> for SampledSdfError {
    fn from(value: FieldError) -> Self {
        Self::Field(value)
    }
}

impl SampledSdf {
    /// Samples the source field at every node of a regular grid.
    ///
    /// Resolution is the number of samples per axis, not the number of cells;
    /// every axis must contain at least two samples.
    pub fn build(
        field: &FieldProgram,
        bounds: Aabb,
        resolution: [usize; 3],
    ) -> Result<Self, SampledSdfError> {
        let bounds = Aabb::new(bounds.min, bounds.max)
            .map_err(|_| SampledSdfError::InvalidBounds)?;

        if resolution.iter().any(|value| *value < 2) {
            return Err(SampledSdfError::InvalidResolution);
        }

        let sample_count = resolution[0]
            .checked_mul(resolution[1])
            .and_then(|value| value.checked_mul(resolution[2]))
            .ok_or(SampledSdfError::SampleCountOverflow)?;

        let mut values = Vec::new();
        values
            .try_reserve_exact(sample_count)
            .map_err(|_| SampledSdfError::AllocationFailed)?;

        let extent = bounds.max - bounds.min;
        for z in 0..resolution[2] {
            let pz = bounds.min.z
                + extent.z * (z as f32 / (resolution[2] - 1) as f32);
            for y in 0..resolution[1] {
                let py = bounds.min.y
                    + extent.y * (y as f32 / (resolution[1] - 1) as f32);
                for x in 0..resolution[0] {
                    let px = bounds.min.x
                        + extent.x * (x as f32 / (resolution[0] - 1) as f32);
                    let sample = field.sample(Vec3::new(px, py, pz))?;
                    if !sample.value.is_finite() {
                        return Err(SampledSdfError::InvalidFieldValue);
                    }
                    values.push(sample.value);
                }
            }
        }

        debug_assert_eq!(values.len(), sample_count);
        Ok(Self {
            bounds,
            resolution,
            values,
        })
    }

    pub fn resolution(&self) -> [usize; 3] {
        self.resolution
    }

    pub fn sample_count(&self) -> usize {
        self.values.len()
    }

    /// Scalar payload size only; excludes the Vec allocation header/capacity slack.
    pub fn storage_bytes(&self) -> usize {
        self.values.len() * std::mem::size_of::<f32>()
    }

    /// Allocated scalar capacity in bytes, including any allocator over-reservation.
    pub fn allocation_bytes(&self) -> usize {
        self.values.capacity() * std::mem::size_of::<f32>()
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// Trilinearly interpolates the sampled field. Returns None outside its domain.
    pub fn sample(&self, position: Vec3) -> Option<f32> {
        if !position.x.is_finite()
            || !position.y.is_finite()
            || !position.z.is_finite()
            || position.x < self.bounds.min.x
            || position.y < self.bounds.min.y
            || position.z < self.bounds.min.z
            || position.x > self.bounds.max.x
            || position.y > self.bounds.max.y
            || position.z > self.bounds.max.z
        {
            return None;
        }

        let extent = self.bounds.max - self.bounds.min;
        let coordinates = [
            ((position.x - self.bounds.min.x) / extent.x)
                * (self.resolution[0] - 1) as f32,
            ((position.y - self.bounds.min.y) / extent.y)
                * (self.resolution[1] - 1) as f32,
            ((position.z - self.bounds.min.z) / extent.z)
                * (self.resolution[2] - 1) as f32,
        ];

        let mut lower = [0usize; 3];
        let mut upper = [0usize; 3];
        let mut fraction = [0.0_f32; 3];
        for axis in 0..3 {
            let max_index = self.resolution[axis] - 1;
            let coordinate = coordinates[axis].clamp(0.0, max_index as f32);
            lower[axis] = (coordinate.floor() as usize).min(max_index);
            upper[axis] = (lower[axis] + 1).min(max_index);
            fraction[axis] = coordinate - lower[axis] as f32;
        }

        let c000 = self.value(lower[0], lower[1], lower[2]);
        let c100 = self.value(upper[0], lower[1], lower[2]);
        let c010 = self.value(lower[0], upper[1], lower[2]);
        let c110 = self.value(upper[0], upper[1], lower[2]);
        let c001 = self.value(lower[0], lower[1], upper[2]);
        let c101 = self.value(upper[0], lower[1], upper[2]);
        let c011 = self.value(lower[0], upper[1], upper[2]);
        let c111 = self.value(upper[0], upper[1], upper[2]);

        let x00 = lerp(c000, c100, fraction[0]);
        let x10 = lerp(c010, c110, fraction[0]);
        let x01 = lerp(c001, c101, fraction[0]);
        let x11 = lerp(c011, c111, fraction[0]);
        let y0 = lerp(x00, x10, fraction[1]);
        let y1 = lerp(x01, x11, fraction[1]);
        Some(lerp(y0, y1, fraction[2]))
    }

    fn value(&self, x: usize, y: usize, z: usize) -> f32 {
        self.values[x + self.resolution[0] * (y + self.resolution[1] * z)]
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::{SampledSdf, SampledSdfError};
    use crate::geometry::{
        implicit::{FieldProgram, Vec3},
        sampling::Aabb,
    };

    fn bounds(extent: f32) -> Aabb {
        Aabb::new(
            Vec3::new(-extent, -extent, -extent),
            Vec3::new(extent, extent, extent),
        )
        .unwrap()
    }

    #[test]
    fn grid_nodes_match_the_source_field() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.75, 1).unwrap();
        let grid = SampledSdf::build(&field, bounds(1.0), [17, 17, 17]).unwrap();
        assert_eq!(grid.sample_count(), 17 * 17 * 17);
        assert_eq!(grid.storage_bytes(), 17 * 17 * 17 * 4);

        for point in [
            Vec3::new(-1.0, -1.0, -1.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.5, -0.25, 0.75),
            Vec3::new(1.0, 1.0, 1.0),
        ] {
            let reference = field.sample(point).unwrap().value;
            let sampled = grid.sample(point).unwrap();
            assert!((reference - sampled).abs() <= 1.0e-6);
        }
    }

    #[test]
    fn interpolation_error_decreases_with_grid_resolution() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.75, 1).unwrap();
        let low = SampledSdf::build(&field, bounds(1.0), [9, 9, 9]).unwrap();
        let high = SampledSdf::build(&field, bounds(1.0), [33, 33, 33]).unwrap();
        let mut low_error = 0.0_f64;
        let mut high_error = 0.0_f64;

        for index in 1..=257 {
            let point = Vec3::new(
                ((index as f32 * 0.7548777).fract() * 2.0 - 1.0) * 0.95,
                ((index as f32 * 0.5698403).fract() * 2.0 - 1.0) * 0.95,
                ((index as f32 * 0.4385790).fract() * 2.0 - 1.0) * 0.95,
            );
            let reference = f64::from(field.sample(point).unwrap().value);
            low_error += (f64::from(low.sample(point).unwrap()) - reference).abs();
            high_error += (f64::from(high.sample(point).unwrap()) - reference).abs();
        }

        assert!(
            high_error < low_error,
            "higher-resolution grid did not improve interpolation error: low={low_error}, high={high_error}"
        );
    }

    #[test]
    fn queries_outside_the_grid_domain_are_rejected() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.5, 0).unwrap();
        let grid = SampledSdf::build(&field, bounds(1.0), [8, 8, 8]).unwrap();
        assert_eq!(grid.sample(Vec3::new(1.01, 0.0, 0.0)), None);
        assert_eq!(grid.sample(Vec3::new(f32::NAN, 0.0, 0.0)), None);
    }

    #[test]
    fn invalid_bounds_are_reported_separately_from_resolution_errors() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.5, 0).unwrap();
        let invalid = Aabb { min: Vec3::ZERO, max: Vec3::ZERO };
        assert!(matches!(
            SampledSdf::build(&field, invalid, [8, 8, 8]),
            Err(SampledSdfError::InvalidBounds)
        ));
    }

    #[test]
    fn invalid_grid_dimensions_are_rejected() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.5, 0).unwrap();
        assert!(matches!(
            SampledSdf::build(&field, bounds(1.0), [1, 8, 8]),
            Err(SampledSdfError::InvalidResolution)
        ));
        assert!(matches!(
            SampledSdf::build(&field, bounds(1.0), [usize::MAX, 2, 2]),
            Err(SampledSdfError::SampleCountOverflow)
        ));
    }
}
