use super::{
    cache::ProceduralGeometry,
    sampling::{Aabb, AdaptiveSurfelSampler, SamplingError, Surfel},
};

/// A set of independently cached procedural objects rendered as one scene.
///
/// Each object retains its own field and surfel-cache revision. The renderer
/// receives a flattened surfel list, while sampling and cache invalidation
/// remain object-local.
#[derive(Default)]
pub struct ProceduralScene {
    objects: Vec<ProceduralGeometry>,
}

impl ProceduralScene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_objects(objects: impl IntoIterator<Item = ProceduralGeometry>) -> Self {
        Self {
            objects: objects.into_iter().collect(),
        }
    }

    pub fn add_object(&mut self, object: ProceduralGeometry) {
        self.objects.push(object);
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    /// Rebuilds each object's cache using the same sampler and scene-space bounds.
    /// A failed object rebuild is returned immediately; stale caches are never
    /// exposed by cached_surfels().
    pub fn rebuild_surfels(
        &mut self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Result<(), SamplingError> {
        for object in &mut self.objects {
            object.rebuild_surfels(sampler, bounds)?;
        }
        Ok(())
    }

    /// Flattens all object caches in stable scene insertion order. Returns None
    /// unless every object's cache matches the supplied sampler and bounds.
    pub fn cached_surfels(
        &self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Option<Vec<Surfel>> {
        let mut combined = Vec::new();
        for object in &self.objects {
            let samples = object.cached_surfels(sampler, bounds)?;
            combined.extend(samples.surfels.iter().copied());
        }
        Some(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::ProceduralScene;
    use crate::geometry::{
        cache::{ProceduralGeometry, SurfelCacheState},
        implicit::{FieldProgram, Vec3},
        sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig},
    };

    fn scene_bounds() -> Aabb {
        Aabb::new(
            Vec3::new(-2.0, -2.0, -2.0),
            Vec3::new(2.0, 2.0, 2.0),
        )
        .unwrap()
    }

    #[test]
    fn independently_cached_objects_flatten_in_stable_scene_order() {
        let first = FieldProgram::sphere(Vec3::ZERO, 0.42, 11)
            .unwrap()
            .transformed(Vec3::new(-0.45, 0.0, 0.0), Vec3::ZERO, 1.0)
            .unwrap();
        let second = FieldProgram::rounded_box(
            Vec3::ZERO,
            Vec3::new(0.36, 0.36, 0.36),
            0.08,
            22,
        )
        .unwrap()
        .transformed(Vec3::new(0.42, 0.0, 0.08), Vec3::new(0.0, 0.2, 0.0), 1.0)
        .unwrap();
        let third = FieldProgram::capsule(
            Vec3::new(0.0, -0.32, 0.0),
            Vec3::new(0.0, 0.32, 0.0),
            0.18,
            33,
        )
        .unwrap()
        .transformed(Vec3::new(0.0, 0.0, 0.22), Vec3::new(0.1, 0.0, 0.0), 1.0)
        .unwrap();

        let mut scene = ProceduralScene::with_objects([
            ProceduralGeometry::new(first),
            ProceduralGeometry::new(second),
            ProceduralGeometry::new(third),
        ]);
        let bounds = scene_bounds();
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.16)).unwrap();

        assert_eq!(scene.object_count(), 3);
        assert!(scene.cached_surfels(&sampler, bounds).is_none());

        scene.rebuild_surfels(&sampler, bounds).unwrap();
        let combined = scene.cached_surfels(&sampler, bounds).unwrap();
        assert!(!combined.is_empty());
        assert!(combined.iter().any(|surfel| surfel.material_id == 11));
        assert!(combined.iter().any(|surfel| surfel.material_id == 22));
        assert!(combined.iter().any(|surfel| surfel.material_id == 33));

        let first_order = combined.clone();
        let second_order = scene.cached_surfels(&sampler, bounds).unwrap();
        assert_eq!(first_order, second_order);
    }

    #[test]
    fn scene_cache_is_unavailable_when_any_object_is_stale() {
        let first = FieldProgram::sphere(Vec3::ZERO, 0.4, 1).unwrap();
        let second = FieldProgram::sphere(Vec3::ZERO, 0.3, 2)
            .unwrap()
            .transformed(Vec3::new(0.5, 0.0, 0.0), Vec3::ZERO, 1.0)
            .unwrap();
        let mut scene = ProceduralScene::with_objects([
            ProceduralGeometry::new(first),
            ProceduralGeometry::new(second),
        ]);
        let bounds = scene_bounds();
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.2)).unwrap();
        scene.rebuild_surfels(&sampler, bounds).unwrap();
        assert!(scene.cached_surfels(&sampler, bounds).is_some());

        let mut replacement_scene = ProceduralScene::new();
        replacement_scene.add_object(ProceduralGeometry::new(
            FieldProgram::sphere(Vec3::ZERO, 0.4, 1).unwrap(),
        ));
        replacement_scene.rebuild_surfels(&sampler, bounds).unwrap();
        assert_eq!(
            replacement_scene.objects[0].cache_state(&AdaptiveSurfelSampler::new(
                SamplerConfig::for_error(0.1)
            ).unwrap(), bounds),
            SurfelCacheState::Stale
        );
        assert!(replacement_scene.cached_surfels(
            &AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.1)).unwrap(),
            bounds
        ).is_none());
    }
}
