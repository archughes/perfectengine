use super::{
    cache::ProceduralGeometry,
    implicit::{FieldError, FieldProgram, Vec3},
    sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, SamplingError, SamplingResult, Surfel},
    visibility::{ClusterBuildConfig, SurfelClusterTree, VisibilityError},
};

/// Local translation, Euler rotation, and positive uniform scale for a scene node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneTransform {
    pub translation: Vec3,
    pub rotation_euler: Vec3,
    pub uniform_scale: f32,
}

impl SceneTransform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation_euler: Vec3::ZERO,
        uniform_scale: 1.0,
    };

    pub const fn new(translation: Vec3, rotation_euler: Vec3, uniform_scale: f32) -> Self {
        Self {
            translation,
            rotation_euler,
            uniform_scale,
        }
    }

    fn apply(self, field: FieldProgram) -> Result<FieldProgram, FieldError> {
        field.transformed(self.translation, self.rotation_euler, self.uniform_scale)
    }
}

/// A node may own geometry, act as a transform parent, or do both.
///
/// Geometry remains independently revisioned. The world-space sampled cache is
/// keyed by the complete root-to-node transform path, so moving any ancestor
/// invalidates descendant captures without invalidating unrelated branches.
pub struct SceneNode {
    transform: SceneTransform,
    geometry: Option<ProceduralGeometry>,
    children: Vec<SceneNode>,
    structure_revision: u64,
    cache: Option<SceneNodeCache>,
}

struct SceneNodeCache {
    field_revision: u64,
    transform_path: Vec<SceneTransform>,
    bounds: Aabb,
    sampler_config: super::sampling::SamplerConfig,
    result: SamplingResult,
}

impl SceneNode {
    pub fn new(transform: SceneTransform) -> Self {
        Self {
            transform,
            geometry: None,
            children: Vec::new(),
            structure_revision: 0,
            cache: None,
        }
    }

    pub fn with_geometry(geometry: ProceduralGeometry, transform: SceneTransform) -> Self {
        Self {
            transform,
            geometry: Some(geometry),
            children: Vec::new(),
            structure_revision: 1,
            cache: None,
        }
    }

    pub fn transform(&self) -> SceneTransform {
        self.transform
    }

    pub fn set_transform(&mut self, transform: SceneTransform) {
        self.transform = transform;
    }

    pub fn geometry(&self) -> Option<&ProceduralGeometry> {
        self.geometry.as_ref()
    }

    pub fn geometry_mut(&mut self) -> Option<&mut ProceduralGeometry> {
        self.geometry.as_mut()
    }

    pub fn add_child(&mut self, child: SceneNode) {
        self.children.push(child);
        self.structure_revision = self.structure_revision.wrapping_add(1);
    }

    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    pub fn child(&self, index: usize) -> Option<&SceneNode> {
        self.children.get(index)
    }

    pub fn child_mut(&mut self, index: usize) -> Option<&mut SceneNode> {
        self.children.get_mut(index)
    }

    pub fn remove_child(&mut self, index: usize) -> Option<SceneNode> {
        if index < self.children.len() {
            self.structure_revision = self.structure_revision.wrapping_add(1);
            Some(self.children.remove(index))
        } else {
            None
        }
    }
}

struct SceneVisibilityCache {
    source_surfels: Vec<Surfel>,
    field_revisions: Vec<u64>,
    sampler_config: SamplerConfig,
    bounds: Aabb,
    build_config: ClusterBuildConfig,
    object_count: usize,
    node_count: usize,
    structure_signature: Vec<(u64, bool)>,
    transform_signature: Vec<SceneTransform>,
    tree: SurfelClusterTree,
}

/// A deterministic depth-first scene graph of independently cached procedural objects.
///
/// Rendering consumes a flattened surfel vector in node/child insertion order.
/// Sampling and cache invalidation remain local to each geometry node. The optional
/// visibility hierarchy follows the same lifecycle: transform-only changes can refit
/// its existing partition, while field/sampler/bounds/topology changes rebuild it.
#[derive(Default)]
pub struct ProceduralScene {
    roots: Vec<SceneNode>,
    visibility_cache: Option<SceneVisibilityCache>,
    visibility_build_revision: u64,
}

impl ProceduralScene {
    pub fn new() -> Self {
        Self::default()
    }

    /// Convenience constructor for a flat scene; each geometry becomes an identity root.
    pub fn with_objects(objects: impl IntoIterator<Item = ProceduralGeometry>) -> Self {
        let roots = objects
            .into_iter()
            .map(|object| SceneNode::with_geometry(object, SceneTransform::IDENTITY))
            .collect();
        Self {
            roots,
            visibility_cache: None,
            visibility_build_revision: 0,
        }
    }

    pub fn add_object(&mut self, object: ProceduralGeometry) {
        self.add_root(SceneNode::with_geometry(object, SceneTransform::IDENTITY));
    }

    pub fn add_root(&mut self, node: SceneNode) {
        self.roots.push(node);
    }

    pub fn root_count(&self) -> usize {
        self.roots.len()
    }

    pub fn root(&self, index: usize) -> Option<&SceneNode> {
        self.roots.get(index)
    }

    pub fn root_mut(&mut self, index: usize) -> Option<&mut SceneNode> {
        self.roots.get_mut(index)
    }

    /// Counts geometry-bearing nodes, including nested children.
    pub fn object_count(&self) -> usize {
        self.roots.iter().map(count_node_objects).sum()
    }

    /// Returns the geometry at a depth-first object index.
    pub fn object(&self, index: usize) -> Option<&ProceduralGeometry> {
        let mut remaining = index;
        self.roots
            .iter()
            .find_map(|root| geometry_at(root, &mut remaining))
    }

    /// Mutable access preserves each geometry's revision/invalidation rules.
    pub fn object_mut(&mut self, index: usize) -> Option<&mut ProceduralGeometry> {
        let mut remaining = index;
        self.roots
            .iter_mut()
            .find_map(|root| geometry_at_mut(root, &mut remaining))
    }

    /// Removes the geometry at a depth-first object index, leaving its node/children intact.
    pub fn remove_object(&mut self, index: usize) -> Option<ProceduralGeometry> {
        let mut remaining = index;
        self.roots
            .iter_mut()
            .find_map(|root| remove_geometry_at(root, &mut remaining))
    }

    /// Rebuilds each geometry's world-space cache from its full ancestor transform path.
    ///
    /// The field is cloned and wrapped from leaf transform to root transform, matching
    /// the implicit-field transform evaluation order. Any invalid transform or failed
    /// sample returns an error; cached_surfels() will not expose stale path keys.
    pub fn rebuild_surfels(
        &mut self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Result<(), SamplingError> {
        let mut transform_path = Vec::new();
        for root in &mut self.roots {
            rebuild_node(root, &mut transform_path, sampler, bounds)?;
        }
        Ok(())
    }

    /// Flattens caches in stable depth-first insertion order. Returns None unless
    /// every geometry cache matches its field revision, transform path, sampler, and bounds.
    pub fn cached_surfels(
        &self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Option<Vec<Surfel>> {
        let mut combined = Vec::new();
        let mut transform_path = Vec::new();
        for root in &self.roots {
            collect_cached_node(root, &mut transform_path, sampler, bounds, &mut combined)?;
        }
        Some(combined)
    }

    /// Returns cached per-object sampling results in depth-first scene order.
    /// Returns None unless every geometry cache matches the current field revision,
    /// transform path, sampler settings, and bounds.
    pub fn cached_sampling_results(
        &self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
    ) -> Option<Vec<&SamplingResult>> {
        let mut results = Vec::new();
        let mut transform_path = Vec::new();
        for root in &self.roots {
            collect_cached_results(root, &mut transform_path, sampler, bounds, &mut results)?;
        }
        Some(results)
    }

    /// Returns a visibility hierarchy for the current, fully valid scene cache.
    ///
    /// Reuses the hierarchy when source data is unchanged. Transform-only changes
    /// refit node metadata when the sample count is stable; field revisions,
    /// sampler/bounds changes, scene structure changes, and sample-count changes
    /// rebuild the hierarchy. Returns None until all geometry sampling caches are
    /// current, or when the scene contains no surfels.
    pub fn cached_visibility_tree(
        &mut self,
        sampler: &AdaptiveSurfelSampler,
        bounds: Aabb,
        build_config: ClusterBuildConfig,
    ) -> Result<Option<&SurfelClusterTree>, VisibilityError> {
        let mut field_revisions = Vec::new();
        let mut structure_signature = Vec::new();
        let mut transform_signature = Vec::new();
        for root in &self.roots {
            collect_field_revisions(root, &mut field_revisions);
            collect_scene_structure(root, &mut structure_signature);
            collect_scene_transforms(root, &mut transform_signature);
        }

        let object_count = self.object_count();
        let node_count = self.roots.iter().map(count_scene_nodes).sum::<usize>();
        let sampler_config = sampler.config();

        // Avoid flattening/copying every surfel on the steady-state path.
        let cache_matches = self.visibility_cache.as_ref().map_or(false, |cache| {
            cache.build_config == build_config
                && cache.field_revisions == field_revisions
                && cache.sampler_config == sampler_config
                && cache.bounds == bounds
                && cache.object_count == object_count
                && cache.node_count == node_count
                && cache.structure_signature == structure_signature
                && cache.transform_signature == transform_signature
        });
        if cache_matches {
            return Ok(self.visibility_cache.as_ref().map(|cache| &cache.tree));
        }

        let Some(surfels) = self.cached_surfels(sampler, bounds) else {
            return Ok(None);
        };
        if surfels.is_empty() {
            self.visibility_cache = None;
            return Ok(None);
        }

        let must_rebuild = self.visibility_cache.as_ref().map_or(true, |cache| {
            cache.build_config != build_config
                || cache.field_revisions != field_revisions
                || cache.sampler_config != sampler_config
                || cache.bounds != bounds
                || cache.object_count != object_count
                || cache.node_count != node_count
                || cache.structure_signature != structure_signature
                || cache.source_surfels.len() != surfels.len()
        });

        if must_rebuild {
            let tree = SurfelClusterTree::build(&surfels, build_config)?;
            self.visibility_build_revision = self.visibility_build_revision.wrapping_add(1);
            self.visibility_cache = Some(SceneVisibilityCache {
                source_surfels: surfels,
                field_revisions,
                sampler_config,
                bounds,
                build_config,
                object_count,
                node_count,
                structure_signature,
                transform_signature,
                tree,
            });
        } else if let Some(cache) = self.visibility_cache.as_mut() {
            if cache.source_surfels != surfels {
                cache.tree.refit(&surfels)?;
                cache.source_surfels = surfels;
            }
            cache.transform_signature = transform_signature;
        }

        Ok(self.visibility_cache.as_ref().map(|cache| &cache.tree))
    }
}

fn count_scene_nodes(node: &SceneNode) -> usize {
    1 + node.children.iter().map(count_scene_nodes).sum::<usize>()
}

fn collect_scene_structure(node: &SceneNode, signature: &mut Vec<(u64, bool)>) {
    signature.push((node.structure_revision, node.geometry.is_some()));
    for child in &node.children {
        collect_scene_structure(child, signature);
    }
}

fn collect_field_revisions(node: &SceneNode, revisions: &mut Vec<u64>) {
    if let Some(geometry) = node.geometry.as_ref() {
        revisions.push(geometry.field_revision());
    }
    for child in &node.children {
        collect_field_revisions(child, revisions);
    }
}

fn collect_scene_transforms(node: &SceneNode, transforms: &mut Vec<SceneTransform>) {
    transforms.push(node.transform);
    for child in &node.children {
        collect_scene_transforms(child, transforms);
    }
}

fn count_node_objects(node: &SceneNode) -> usize {
    (if node.geometry.is_some() { 1 } else { 0 })
        + node.children.iter().map(count_node_objects).sum::<usize>()
}

fn geometry_at<'a>(node: &'a SceneNode, remaining: &mut usize) -> Option<&'a ProceduralGeometry> {
    if let Some(geometry) = node.geometry.as_ref() {
        if *remaining == 0 {
            return Some(geometry);
        }
        *remaining -= 1;
    }
    node.children
        .iter()
        .find_map(|child| geometry_at(child, remaining))
}

fn geometry_at_mut<'a>(
    node: &'a mut SceneNode,
    remaining: &mut usize,
) -> Option<&'a mut ProceduralGeometry> {
    if node.geometry.is_some() {
        if *remaining == 0 {
            return node.geometry.as_mut();
        }
        *remaining -= 1;
    }
    node.children
        .iter_mut()
        .find_map(|child| geometry_at_mut(child, remaining))
}

fn remove_geometry_at(node: &mut SceneNode, remaining: &mut usize) -> Option<ProceduralGeometry> {
    if node.geometry.is_some() {
        if *remaining == 0 {
            node.cache = None;
            node.structure_revision = node.structure_revision.wrapping_add(1);
            return node.geometry.take();
        }
        *remaining -= 1;
    }
    node.children
        .iter_mut()
        .find_map(|child| remove_geometry_at(child, remaining))
}

fn rebuild_node(
    node: &mut SceneNode,
    transform_path: &mut Vec<SceneTransform>,
    sampler: &AdaptiveSurfelSampler,
    bounds: Aabb,
) -> Result<(), SamplingError> {
    transform_path.push(node.transform);

    if let Some(geometry) = node.geometry.as_ref() {
        let cache_is_current = node.cache.as_ref().map_or(false, |cache| {
            cache.field_revision == geometry.field_revision()
                && cache.transform_path.as_slice() == transform_path.as_slice()
                && cache.bounds == bounds
                && cache.sampler_config == sampler.config()
        });

        // Reuse unaffected object caches. A parent transform changes the path
        // only for its descendants; unrelated roots retain their sampled data.
        if !cache_is_current {
            let mut world_field = geometry.field().clone();
            for transform in transform_path.iter().rev().copied() {
                world_field = transform.apply(world_field)?;
            }
            let result = sampler.sample(&world_field, bounds)?;
            node.cache = Some(SceneNodeCache {
                field_revision: geometry.field_revision(),
                transform_path: transform_path.clone(),
                bounds,
                sampler_config: sampler.config(),
                result,
            });
        }
    }

    for child in &mut node.children {
        rebuild_node(child, transform_path, sampler, bounds)?;
    }

    transform_path.pop();
    Ok(())
}

fn collect_cached_results<'a>(
    node: &'a SceneNode,
    transform_path: &mut Vec<SceneTransform>,
    sampler: &AdaptiveSurfelSampler,
    bounds: Aabb,
    results: &mut Vec<&'a SamplingResult>,
) -> Option<()> {
    transform_path.push(node.transform);

    if let Some(geometry) = node.geometry.as_ref() {
        let cache = node.cache.as_ref()?;
        if cache.field_revision != geometry.field_revision()
            || cache.transform_path.as_slice() != transform_path.as_slice()
            || cache.bounds != bounds
            || cache.sampler_config != sampler.config()
        {
            return None;
        }
        results.push(&cache.result);
    }

    for child in &node.children {
        collect_cached_results(child, transform_path, sampler, bounds, results)?;
    }

    transform_path.pop();
    Some(())
}

fn collect_cached_node(
    node: &SceneNode,
    transform_path: &mut Vec<SceneTransform>,
    sampler: &AdaptiveSurfelSampler,
    bounds: Aabb,
    combined: &mut Vec<Surfel>,
) -> Option<()> {
    transform_path.push(node.transform);

    if let Some(geometry) = node.geometry.as_ref() {
        let cache = node.cache.as_ref()?;
        if cache.field_revision != geometry.field_revision()
            || cache.transform_path.as_slice() != transform_path.as_slice()
            || cache.bounds != bounds
            || cache.sampler_config != sampler.config()
        {
            return None;
        }
        combined.extend(cache.result.surfels.iter().copied());
    }

    for child in &node.children {
        collect_cached_node(child, transform_path, sampler, bounds, combined)?;
    }

    transform_path.pop();
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{ProceduralScene, SceneNode, SceneTransform};
    use crate::geometry::{
        cache::ProceduralGeometry,
        implicit::{FieldProgram, Vec3},
        sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig},
        visibility::{ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityView},
    };

    fn scene_bounds() -> Aabb {
        Aabb::new(Vec3::new(-2.0, -2.0, -2.0), Vec3::new(2.0, 2.0, 2.0)).unwrap()
    }

    fn sampler(error: f32) -> AdaptiveSurfelSampler {
        AdaptiveSurfelSampler::new(SamplerConfig::for_error(error)).unwrap()
    }

    fn average_position_for_material(surfels: &[super::Surfel], material_id: u32) -> Vec3 {
        let mut sum = Vec3::ZERO;
        let mut count = 0.0;
        for surfel in surfels
            .iter()
            .filter(|surfel| surfel.material_id == material_id)
        {
            sum = sum + surfel.position;
            count += 1.0;
        }
        assert!(count > 0.0, "material {material_id} produced no surfels");
        sum / count
    }

    #[test]
    fn nested_scene_nodes_compose_transforms_and_flatten_in_depth_first_order() {
        let mut parent = SceneNode::new(SceneTransform::new(
            Vec3::new(0.0, 0.3, 0.0),
            Vec3::new(0.0, 0.0, std::f32::consts::FRAC_PI_2),
            1.0,
        ));
        parent.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(FieldProgram::sphere(Vec3::ZERO, 0.42, 11).unwrap()),
            SceneTransform::new(Vec3::new(0.5, 0.0, 0.0), Vec3::ZERO, 1.0),
        ));
        parent.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(
                FieldProgram::rounded_box(Vec3::ZERO, Vec3::new(0.34, 0.34, 0.34), 0.08, 22)
                    .unwrap(),
            ),
            SceneTransform::new(Vec3::new(-0.45, 0.0, 0.0), Vec3::ZERO, 1.0),
        ));

        let capsule = FieldProgram::capsule(
            Vec3::new(-0.28, 0.0, 0.0),
            Vec3::new(0.28, 0.0, 0.0),
            0.18,
            33,
        )
        .unwrap();
        let mut scene = ProceduralScene::new();
        scene.add_root(parent);
        scene.add_object(ProceduralGeometry::new(
            capsule
                .transformed(Vec3::new(0.0, -0.45, 0.2), Vec3::ZERO, 1.0)
                .unwrap(),
        ));

        let bounds = scene_bounds();
        let sampler = sampler(0.16);
        assert_eq!(scene.root_count(), 2);
        assert_eq!(scene.object_count(), 3);
        assert!(scene.cached_surfels(&sampler, bounds).is_none());

        scene.rebuild_surfels(&sampler, bounds).unwrap();
        let combined = scene.cached_surfels(&sampler, bounds).unwrap();
        assert!(!combined.is_empty());
        for material_id in [11, 22, 33] {
            assert!(
                combined
                    .iter()
                    .any(|surfel| surfel.material_id == material_id)
            );
        }

        // Child translation (0.5,0,0), then parent Z rotation and translation,
        // places the first sphere at approximately (0,0.8,0).
        let sphere_center = average_position_for_material(&combined, 11);
        assert!(
            sphere_center.x.abs() < 0.12,
            "unexpected nested X center: {}",
            sphere_center.x
        );
        assert!(
            (sphere_center.y - 0.8).abs() < 0.14,
            "unexpected nested Y center: {}",
            sphere_center.y
        );

        let first_order = combined.clone();
        let second_order = scene.cached_surfels(&sampler, bounds).unwrap();
        assert_eq!(first_order, second_order);
    }

    #[test]
    fn moving_one_parent_reuses_unrelated_root_geometry_cache() {
        let mut parent = SceneNode::new(SceneTransform::IDENTITY);
        parent.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(FieldProgram::sphere(Vec3::ZERO, 0.4, 1).unwrap()),
            SceneTransform::new(Vec3::new(0.25, 0.0, 0.0), Vec3::ZERO, 1.0),
        ));

        let unrelated_root = SceneNode::with_geometry(
            ProceduralGeometry::new(FieldProgram::sphere(Vec3::ZERO, 0.3, 2).unwrap()),
            SceneTransform::new(Vec3::new(-0.6, 0.0, 0.0), Vec3::ZERO, 1.0),
        );

        let mut scene = ProceduralScene::new();
        scene.add_root(parent);
        scene.add_root(unrelated_root);
        let bounds = scene_bounds();
        let sampler = sampler(0.18);
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let unrelated_cache = scene.roots[1]
            .cache
            .as_ref()
            .expect("unrelated root cache should be populated")
            .result
            .surfels
            .as_ptr();
        let previous_child_cache = scene.roots[0].children[0]
            .cache
            .as_ref()
            .expect("child cache should be populated")
            .result
            .surfels
            .as_ptr();

        scene
            .root_mut(0)
            .unwrap()
            .set_transform(SceneTransform::new(
                Vec3::new(0.0, 0.35, 0.0),
                Vec3::ZERO,
                1.0,
            ));
        assert!(scene.cached_surfels(&sampler, bounds).is_none());
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let unchanged_cache = scene.roots[1]
            .cache
            .as_ref()
            .expect("unrelated root cache should remain populated")
            .result
            .surfels
            .as_ptr();
        let rebuilt_child_cache = scene.roots[0].children[0]
            .cache
            .as_ref()
            .expect("descendant cache should be rebuilt")
            .result
            .surfels
            .as_ptr();
        assert_eq!(unrelated_cache, unchanged_cache);
        assert_ne!(previous_child_cache, rebuilt_child_cache);

        let combined = scene.cached_surfels(&sampler, bounds).unwrap();
        let child_center = average_position_for_material(&combined, 1);
        let unrelated_center = average_position_for_material(&combined, 2);
        assert!((child_center.y - 0.35).abs() < 0.12);
        assert!(unrelated_center.x < -0.45);
        assert!(unrelated_center.y.abs() < 0.08);
    }

    #[test]
    fn ancestor_transform_field_and_sampler_changes_invalidate_descendant_caches() {
        let mut parent = SceneNode::new(SceneTransform::IDENTITY);
        parent.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(FieldProgram::sphere(Vec3::ZERO, 0.4, 1).unwrap()),
            SceneTransform::IDENTITY,
        ));
        parent.add_child(SceneNode::with_geometry(
            ProceduralGeometry::new(
                FieldProgram::sphere(Vec3::ZERO, 0.3, 2)
                    .unwrap()
                    .transformed(Vec3::new(0.5, 0.0, 0.0), Vec3::ZERO, 1.0)
                    .unwrap(),
            ),
            SceneTransform::IDENTITY,
        ));

        let mut scene = ProceduralScene::new();
        scene.add_root(parent);
        let bounds = scene_bounds();
        let initial_sampler = sampler(0.2);
        scene.rebuild_surfels(&initial_sampler, bounds).unwrap();
        assert!(scene.cached_surfels(&initial_sampler, bounds).is_some());

        let changed_sampler = sampler(0.1);
        assert!(scene.cached_surfels(&changed_sampler, bounds).is_none());

        scene
            .root_mut(0)
            .unwrap()
            .set_transform(SceneTransform::new(
                Vec3::new(0.0, 0.35, 0.0),
                Vec3::ZERO,
                1.0,
            ));
        assert!(scene.cached_surfels(&initial_sampler, bounds).is_none());
        scene.rebuild_surfels(&initial_sampler, bounds).unwrap();

        let replacement = FieldProgram::sphere(Vec3::ZERO, 0.25, 9)
            .unwrap()
            .transformed(Vec3::new(-0.35, 0.0, 0.0), Vec3::ZERO, 1.0)
            .unwrap();
        scene
            .object_mut(1)
            .unwrap()
            .replace_field(replacement)
            .unwrap();
        assert!(scene.cached_surfels(&initial_sampler, bounds).is_none());

        assert!(scene.remove_object(0).is_some());
        assert_eq!(scene.object_count(), 1);
        assert!(scene.remove_object(usize::MAX).is_none());
        assert!(
            scene
                .root_mut(0)
                .unwrap()
                .remove_child(usize::MAX)
                .is_none()
        );
    }

    #[test]
    fn scene_visibility_tree_tracks_transform_refits_and_field_revision_rebuilds() {
        let mut scene = ProceduralScene::new();
        scene.add_object(ProceduralGeometry::new(
            FieldProgram::sphere(Vec3::ZERO, 0.42, 41).unwrap(),
        ));
        let bounds = scene_bounds();
        let sampler = sampler(0.22);
        let build_config = ClusterBuildConfig::default();
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let original_surfels = scene.cached_surfels(&sampler, bounds).unwrap();
        let original_tree = scene
            .cached_visibility_tree(&sampler, bounds, build_config)
            .unwrap()
            .expect("valid scene should build a visibility tree");
        assert_eq!(original_tree.input_count(), original_surfels.len());
        let original_tree_ptr = original_tree as *const SurfelClusterTree;
        let original_build_revision = scene.visibility_build_revision;

        let repeated_tree = scene
            .cached_visibility_tree(&sampler, bounds, build_config)
            .unwrap()
            .expect("unchanged scene should reuse its visibility tree");
        let repeated_tree_ptr = repeated_tree as *const SurfelClusterTree;
        assert_eq!(original_tree_ptr, repeated_tree_ptr);

        scene
            .root_mut(0)
            .unwrap()
            .set_transform(SceneTransform::new(
                Vec3::new(0.06, -0.02, 0.01),
                Vec3::ZERO,
                1.0,
            ));
        assert!(
            scene
                .cached_visibility_tree(&sampler, bounds, build_config)
                .unwrap()
                .is_none()
        );
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let transformed_surfels = scene.cached_surfels(&sampler, bounds).unwrap();
        assert_ne!(transformed_surfels, original_surfels);
        let visibility_view = VisibilityView::new(
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 10.0),
            0.05,
            20.0,
            800,
            600,
        );
        let (transformed_tree_ptr, transformed_input_count, fixed_density_surfels) = {
            let transformed_tree = scene
                .cached_visibility_tree(&sampler, bounds, build_config)
                .unwrap()
                .expect("rebuilt scene cache should refresh its visibility tree");
            let tree_ptr = transformed_tree as *const SurfelClusterTree;
            let input_count = transformed_tree.input_count();
            let selection = transformed_tree
                .select(
                    visibility_view,
                    SelectionConfig {
                        enable_cluster_collapse: false,
                        ..SelectionConfig::default()
                    },
                )
                .unwrap();
            (tree_ptr, input_count, selection.surfels)
        };
        // A transform-only edit can change the adaptive sampler's emitted count
        // because its octree is grid-aligned. Preserve the existing partition only
        // when the count is unchanged; a changed count must rebuild the hierarchy.
        let transform_kept_source_count = transformed_surfels.len() == original_surfels.len();
        if transform_kept_source_count {
            assert_eq!(
                transformed_tree_ptr, original_tree_ptr,
                "stable-count transform should refit the existing hierarchy"
            );
            assert_eq!(
                scene.visibility_build_revision, original_build_revision,
                "stable-count transform must not increment the hierarchy build revision"
            );
        } else {
            assert_eq!(
                scene.visibility_build_revision,
                original_build_revision.wrapping_add(1),
                "a transform that changes the sampled surfel count must rebuild the hierarchy",
            );
        }
        let build_revision_after_transform = scene.visibility_build_revision;
        assert_eq!(transformed_input_count, transformed_surfels.len());
        assert_eq!(fixed_density_surfels, transformed_surfels);

        // A field revision invalidates the scene sampling cache and requires a new
        // visibility hierarchy rather than refitting a partition from another field.
        scene
            .object_mut(0)
            .unwrap()
            .replace_field(FieldProgram::sphere(Vec3::ZERO, 0.36, 99).unwrap())
            .unwrap();
        assert!(
            scene
                .cached_visibility_tree(&sampler, bounds, build_config)
                .unwrap()
                .is_none()
        );
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let revised_surfels = scene.cached_surfels(&sampler, bounds).unwrap();
        let (revised_input_count, revised_selection_surfels) = {
            let revised_tree = scene
                .cached_visibility_tree(&sampler, bounds, build_config)
                .unwrap()
                .expect("revised geometry should build a fresh visibility hierarchy");
            let input_count = revised_tree.input_count();
            let selection = revised_tree
                .select(
                    visibility_view,
                    SelectionConfig {
                        enable_cluster_collapse: false,
                        ..SelectionConfig::default()
                    },
                )
                .unwrap();
            (input_count, selection.surfels)
        };
        // The tree lives inline in the scene cache, so its address may remain
        // unchanged when the cache is replaced. Assert the logical build revision.
        assert_eq!(
            scene.visibility_build_revision,
            build_revision_after_transform.wrapping_add(1),
            "field revision must rebuild the hierarchy regardless of the transform outcome",
        );
        assert_eq!(revised_input_count, revised_surfels.len());
        assert_eq!(revised_selection_surfels, revised_surfels);
        assert!(
            revised_selection_surfels
                .iter()
                .all(|item| item.material_id == 99)
        );
    }
}
