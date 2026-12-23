use super::{
    implicit::FieldProgram,
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingError, SamplingResult},
};

/// Current state of the cached renderable surface relative to its build inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfelCacheState {
    Empty,
    Fresh,
    Stale,
}

struct SurfelCacheEntry {
    field_revision: u64,
    bounds: Aabb,
    sampler_config: SamplerConfig,
    result: SamplingResult,
}

/// A local procedural object with a versioned, lazily rebuilt surfel cache.
///
/// Replacing the field increments a monotonically increasing revision. A cached
/// surface is visible only when its field revision, bounds, and sampler settings
/// all match the current inputs. Failed rebuilds leave the previous cache stale
/// rather than publishing incomplete geometry.
pub struct ProceduralGeometry {
    field: FieldProgram,
    field_revision: u64,
    surfel_cache: Option<SurfelCacheEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryCacheError {
    RevisionOverflow,
}

impl ProceduralGeometry {
    pub fn new(field: FieldProgram) -> Self {
        Self {
            field,
            field_revision: 0,
            surfel_cache: None,
        }
    }

    pub fn field(&self) -> &FieldProgram {
        &self.field
    }

    pub fn field_revision(&self) -> u64 {
        self.field_revision
    }

    /// Replaces the procedural source and marks any prior surfel data stale.
    pub fn replace_field(&mut self, field: FieldProgram) -> Result<u64, GeometryCacheError> {
        let next_revision = self
            .field_revision
            .checked_add(1)
            .ok_or(GeometryCacheError::RevisionOverflow)?;

        self.field = field;
        self.field_revision = next_revision;
        Ok(next_revision)
    }

    pub fn cache_state(&self, sampler: &AdaptiveSurfelSampler, bounds: Aabb) -> SurfelCacheState {
        match self.surfel_cache.as_ref() {
            None => SurfelCacheState::Empty,
            Some(entry)
                if entry.field_revision == self.field_revision
                    && entry.bounds == bounds
                    && entry.sampler_config == sampler.config() =>
            {
                SurfelCacheState::Fresh
            }
            Some(_) => SurfelCacheState::Stale,
        }
    }

    /// Returns only a cache built from the current field and sampling inputs.
    pub fn cached_surfels(
        &self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Option<&SamplingResult> {
        if self.cache_state(sampler, bounds) != SurfelCacheState::Fresh {
            return None;
        }
        self.surfel_cache.as_ref().map(|entry| &entry.result)
    }

    /// Rebuilds into a temporary result, publishing it only after sampling succeeds.
    pub fn rebuild_surfels(
        &mut self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Result<(), SamplingError> {
        let result = sampler.sample(&self.field, bounds)?;
        self.surfel_cache = Some(SurfelCacheEntry {
            field_revision: self.field_revision,
            bounds,
            sampler_config: sampler.config(),
            result,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ProceduralGeometry, SurfelCacheState};
    use crate::geometry::{
        implicit::{FieldProgram, Vec3},
        sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig},
    };

    fn bounds() -> Aabb {
        Aabb::new(Vec3::new(-1.5, -1.5, -1.5), Vec3::new(1.5, 1.5, 1.5)).unwrap()
    }

    fn sampler(error: f32) -> AdaptiveSurfelSampler {
        AdaptiveSurfelSampler::new(SamplerConfig::for_error(error)).unwrap()
    }

    #[test]
    fn field_replacement_invalidates_and_rebuilds_the_surfel_cache() {
        let first = FieldProgram::sphere(Vec3::ZERO, 1.0, 1).unwrap();
        let second = FieldProgram::sphere(Vec3::ZERO, 0.72, 2).unwrap();
        let mut geometry = ProceduralGeometry::new(first);
        let sampler = sampler(0.2);
        let bounds = bounds();

        assert_eq!(
            geometry.cache_state(&sampler, bounds),
            SurfelCacheState::Empty
        );
        geometry.rebuild_surfels(&sampler, bounds).unwrap();
        assert_eq!(
            geometry.cache_state(&sampler, bounds),
            SurfelCacheState::Fresh
        );
        assert!(geometry.cached_surfels(&sampler, bounds).is_some());

        assert_eq!(geometry.replace_field(second).unwrap(), 1);
        assert_eq!(
            geometry.cache_state(&sampler, bounds),
            SurfelCacheState::Stale
        );
        assert!(geometry.cached_surfels(&sampler, bounds).is_none());

        geometry.rebuild_surfels(&sampler, bounds).unwrap();
        assert_eq!(
            geometry.cache_state(&sampler, bounds),
            SurfelCacheState::Fresh
        );
        let samples = geometry.cached_surfels(&sampler, bounds).unwrap();
        assert!(
            samples
                .surfels
                .iter()
                .all(|surfel| { (surfel.position.length() - 0.72).abs() <= 2.0e-5 })
        );
        assert!(samples.surfels.iter().all(|surfel| surfel.material_id == 2));
    }

    #[test]
    fn sampler_and_bounds_changes_also_invalidate_the_cache() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.8, 1).unwrap();
        let mut geometry = ProceduralGeometry::new(field);
        let original_sampler = sampler(0.2);
        let original_bounds = bounds();
        geometry
            .rebuild_surfels(&original_sampler, original_bounds)
            .unwrap();

        assert_eq!(
            geometry.cache_state(&sampler(0.1), original_bounds),
            SurfelCacheState::Stale
        );

        let changed_bounds =
            Aabb::new(Vec3::new(-1.25, -1.25, -1.25), Vec3::new(1.25, 1.25, 1.25)).unwrap();
        assert_eq!(
            geometry.cache_state(&original_sampler, changed_bounds),
            SurfelCacheState::Stale
        );
    }

    #[test]
    fn failed_rebuild_does_not_publish_a_fresh_cache() {
        let field = FieldProgram::sphere(Vec3::ZERO, 0.8, 1).unwrap();
        let mut geometry = ProceduralGeometry::new(field);
        let sampler = sampler(0.2);
        let original_bounds = bounds();
        geometry.rebuild_surfels(&sampler, original_bounds).unwrap();
        geometry
            .replace_field(FieldProgram::sphere(Vec3::ZERO, 0.6, 2).unwrap())
            .unwrap();

        let invalid_bounds = Aabb {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        };
        assert!(geometry.rebuild_surfels(&sampler, invalid_bounds).is_err());
        assert_eq!(
            geometry.cache_state(&sampler, original_bounds),
            SurfelCacheState::Stale
        );
        assert!(geometry.cached_surfels(&sampler, original_bounds).is_none());
    }
}
