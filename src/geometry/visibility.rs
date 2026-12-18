//! Experimental view-dependent surfel clustering and conservative visibility selection.
//!
//! This module is deliberately separate from the production renderers. The fixed-density
//! input remains the reference until image error, temporal stability, and end-to-end GPU
//! costs have been measured on the target hardware.

use super::{implicit::Vec3, sampling::Surfel};

const MAX_CLUSTER_REPRESENTATIVES: usize = 48;

type ProjectedSource = (usize, f32, f32, f32);

fn projected_footprint_gap(source: ProjectedSource, representative: ProjectedSource) -> f32 {
    if source.0 == representative.0 {
        return 0.0;
    }

    let distance = (source.1 - representative.1).hypot(source.2 - representative.2);
    let footprint_radius = if source.3 < 0.75 { 0.0 } else { source.3 };
    distance + footprint_radius
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClusterBuildConfig {
    /// Maximum number of source surfels retained in a leaf.
    pub leaf_capacity: usize,
    /// Maximum hierarchy depth. A zero depth keeps one root cluster.
    pub max_depth: u8,
}

impl Default for ClusterBuildConfig {
    fn default() -> Self {
        Self {
            leaf_capacity: 32,
            max_depth: 20,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionConfig {
    /// Maximum screen-space source-footprint gap left by the cluster's selected representatives.
    pub maximum_proxy_coverage_error_pixels: f32,
    /// Preserve every visible source surfel without collapsing eligible clusters.
    pub enable_cluster_collapse: bool,
    /// Reject representatives whose normal cone is wider than this cosine permits.
    pub minimum_normal_cosine: f32,
    /// Maximum view-space depth range allowed for a cluster representative.
    pub maximum_depth_span_world_units: f32,
    /// Keep clusters whose normal cone approaches the view tangent (a silhouette).
    pub silhouette_guard_cosine: f32,
}

impl Default for SelectionConfig {
    fn default() -> Self {
        Self {
            maximum_proxy_coverage_error_pixels: 2.0,
            enable_cluster_collapse: true,
            minimum_normal_cosine: 0.985,
            maximum_depth_span_world_units: 0.005,
            silhouette_guard_cosine: 0.15,
        }
    }
}

/// Camera parameters matching the current renderer's orthographic-like projection.
/// camera_rotation_euler is the rotation actually applied by the renderer (normally the
/// negated camera angles from ViewState). projection_scale is scale / (camera_z - ref_z).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisibilityView {
    pub object_rotation_euler: Vec3,
    pub camera_rotation_euler: Vec3,
    pub reference_position: Vec3,
    pub camera_position: Vec3,
    pub z_offset: f32,
    pub projection_scale: f32,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

impl VisibilityView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        object_rotation_euler: Vec3,
        camera_rotation_euler: Vec3,
        reference_position: Vec3,
        camera_position: Vec3,
        z_offset: f32,
        projection_scale: f32,
        viewport_width: u32,
        viewport_height: u32,
    ) -> Self {
        Self {
            object_rotation_euler,
            camera_rotation_euler,
            reference_position,
            camera_position,
            z_offset,
            projection_scale,
            viewport_width,
            viewport_height,
        }
    }

    fn is_valid(self) -> bool {
        let finite = |v: Vec3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        finite(self.object_rotation_euler)
            && finite(self.camera_rotation_euler)
            && finite(self.reference_position)
            && finite(self.camera_position)
            && self.z_offset.is_finite()
            && self.projection_scale.is_finite()
            && self.projection_scale != 0.0
            && self.viewport_width > 0
            && self.viewport_height > 0
    }

    fn camera_point(self, local_position: Vec3) -> Vec3 {
        let world_position =
            rotate_euler(local_position, self.object_rotation_euler) + self.reference_position;
        let relative_to_camera = world_position - Vec3::new(0.0, 0.0, self.camera_position.z);
        rotate_euler(relative_to_camera, self.camera_rotation_euler) + self.camera_position
    }

    fn camera_normal(self, local_normal: Vec3) -> Vec3 {
        rotate_euler(
            rotate_euler(local_normal, self.object_rotation_euler),
            self.camera_rotation_euler,
        )
    }

    fn screen_point(self, local_position: Vec3) -> (f32, f32) {
        let camera_position = self.camera_point(local_position);
        (
            camera_position.x * self.projection_scale + self.viewport_width as f32 * 0.5,
            -camera_position.y * self.projection_scale + self.viewport_height as f32 * 0.5,
        )
    }

    /// Returns the actual pixel center used by Operations::project and the
    /// oriented-surfel rasterizer. The cast intentionally mirrors Rust's f32
    /// to i32 truncation/saturation behavior.
    fn screen_pixel_center(self, local_position: Vec3) -> Option<(f32, f32)> {
        let (screen_x, screen_y) = self.screen_point(local_position);
        if !screen_x.is_finite() || !screen_y.is_finite() {
            return None;
        }
        Some((screen_x as i32 as f32 + 0.5, screen_y as i32 as f32 + 0.5))
    }

    fn sphere_is_visible(self, center: Vec3, radius: f32) -> bool {
        let camera_center = self.camera_point(center);
        let projected_radius = radius * self.projection_scale.abs();
        let screen_x = camera_center.x * self.projection_scale + self.viewport_width as f32 * 0.5;
        let screen_y = -camera_center.y * self.projection_scale + self.viewport_height as f32 * 0.5;

        // Invalid intermediate values must fail open: uncertainty may cost work, but
        // must never cause the selector to discard potentially visible geometry.
        if !camera_center.x.is_finite()
            || !camera_center.y.is_finite()
            || !camera_center.z.is_finite()
            || !projected_radius.is_finite()
            || !screen_x.is_finite()
            || !screen_y.is_finite()
        {
            return true;
        }

        let width = self.viewport_width as f32;
        let height = self.viewport_height as f32;
        if screen_x + projected_radius < 0.0
            || screen_x - projected_radius > width
            || screen_y + projected_radius < 0.0
            || screen_y - projected_radius > height
        {
            return false;
        }

        // camera_position.z - camera_center.z is the renderer's positive view depth.
        // The sphere is fully behind the near plane only when even its nearest point
        // toward the camera remains behind z_offset.
        self.camera_position.z - camera_center.z + radius >= self.z_offset
    }

    fn cluster_depth_span(self, node: &ClusterNode) -> f32 {
        let minimum = node.bounds_minimum;
        let maximum = node.bounds_maximum;
        let mut minimum_depth = f32::INFINITY;
        let mut maximum_depth = f32::NEG_INFINITY;

        // A rotated AABB's extrema occur at its corners. Evaluating all eight
        // corners bounds the depth of every source surfel center in the node.
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let local = Vec3::new(
                        if x == 0 { minimum.x } else { maximum.x },
                        if y == 0 { minimum.y } else { maximum.y },
                        if z == 0 { minimum.z } else { maximum.z },
                    );
                    let camera_point = self.camera_point(local);
                    if !camera_point.x.is_finite()
                        || !camera_point.y.is_finite()
                        || !camera_point.z.is_finite()
                    {
                        return f32::INFINITY;
                    }
                    let depth = self.camera_position.z - camera_point.z;
                    minimum_depth = minimum_depth.min(depth);
                    maximum_depth = maximum_depth.max(depth);
                }
            }
        }

        maximum_depth - minimum_depth
    }

    fn cluster_rejection_reason(
        self,
        node: &ClusterNode,
        config: SelectionConfig,
    ) -> Option<RejectionReason> {
        if !config.enable_cluster_collapse {
            return Some(RejectionReason::CollapseDisabled);
        }
        let depth_span = self.cluster_depth_span(node);
        if !depth_span.is_finite() || depth_span > config.maximum_depth_span_world_units {
            return Some(RejectionReason::DepthSpan);
        }
        if node.source_count < 13 {
            return Some(RejectionReason::TooFewSources);
        }
        if !node.uniform_material {
            return Some(RejectionReason::MaterialMismatch);
        }
        if node.normal_cone_cos < config.minimum_normal_cosine {
            return Some(RejectionReason::NormalCone);
        }
        let normal = self.camera_normal(node.representative.normal);
        let Some(normal) = normal.normalized() else {
            return Some(RejectionReason::InvalidRepresentativeNormal);
        };

        // Bound the view-facing component of every normal in the cluster's cone.
        let axis_dot = normal.z.clamp(-1.0, 1.0);
        let cone_cos = node.normal_cone_cos.clamp(-1.0, 1.0);
        let cone_sin = (1.0 - cone_cos * cone_cos).max(0.0).sqrt();
        let tangent = (1.0 - axis_dot * axis_dot).max(0.0).sqrt();
        let center_component = axis_dot * cone_cos;
        let uncertainty = tangent * cone_sin;
        let minimum_view_dot = center_component - uncertainty;
        let maximum_view_dot = center_component + uncertainty;

        if minimum_view_dot > config.silhouette_guard_cosine
            || maximum_view_dot < -config.silhouette_guard_cosine
        {
            None
        } else {
            Some(RejectionReason::Silhouette)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VisibilityError {
    EmptyInput,
    InvalidBuildConfig,
    InvalidSelectionConfig,
    InvalidView,
    InvalidSurfel { index: usize },
    SourceCountMismatch { expected: usize, actual: usize },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DepthRejectionStats {
    pub depth: u8,
    pub visited: usize,
    pub culled: usize,
    pub accepted: usize,
    pub collapse_disabled: usize,
    pub depth_span: usize,
    pub too_few_sources: usize,
    pub material_mismatch: usize,
    pub normal_cone: usize,
    pub proxy_coverage_error: usize,
    pub partially_offscreen: usize,
    pub silhouette: usize,
    pub invalid_representative_normal: usize,
    /// Maximum measured view-space AABB depth span among visible nodes at this depth.
    pub maximum_depth_span_world_units: f32,
    /// Maximum proxy coverage error among nodes passing the material/normal/depth gates.
    pub maximum_proxy_coverage_error_pixels: f32,
    /// Minimum normal-cone cosine among visible nodes at this depth.
    pub minimum_normal_cone_cosine: f32,
    /// Maximum normal-cone cosine among visible nodes at this depth.
    pub maximum_normal_cone_cosine: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RejectionReason {
    CollapseDisabled,
    DepthSpan,
    TooFewSources,
    MaterialMismatch,
    NormalCone,
    PartiallyOffscreen,
    ProxyCoverageError,
    Silhouette,
    InvalidRepresentativeNormal,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VisibilityStats {
    pub input_surfels: usize,
    pub output_surfels: usize,
    pub visited_clusters: usize,
    pub culled_clusters: usize,
    pub culled_surfels: usize,
    pub collapsed_clusters: usize,
    pub represented_surfels: usize,
    /// First failing gate for each visible node that was not collapsed.
    pub rejections_by_depth: Vec<DepthRejectionStats>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectionResult {
    /// Selected source surfels and spatially distributed cluster representatives.
    pub surfels: Vec<Surfel>,
    pub stats: VisibilityStats,
}

#[derive(Clone, Copy, Debug)]
struct ClusterNode {
    source_start: usize,
    source_count: usize,
    left: Option<usize>,
    right: Option<usize>,
    representative: Surfel,
    support_radius: f32,
    normal_cone_cos: f32,
    uniform_material: bool,
    first_source_index: usize,
    bounds_minimum: Vec3,
    bounds_maximum: Vec3,
    depth: u8,
}

/// A deterministic binary hierarchy built from a fixed, immutable surfel snapshot.
///
/// The hierarchy uses longest-axis median splits. Each node stores a sphere that encloses
/// every member surfel's support disk, an average normal with a conservative normal-cone
/// bound, a uniform-material flag, and a candidate representative. Input order is retained
/// as a stable tie-break after view-dependent traversal.
pub struct SurfelClusterTree {
    source_surfels: Vec<Surfel>,
    ordered_source_indices: Vec<usize>,
    nodes: Vec<ClusterNode>,
    root: usize,
}

impl SurfelClusterTree {
    pub fn build(surfels: &[Surfel], config: ClusterBuildConfig) -> Result<Self, VisibilityError> {
        if surfels.is_empty() {
            return Err(VisibilityError::EmptyInput);
        }
        if config.leaf_capacity < 2 || config.max_depth > 32 {
            return Err(VisibilityError::InvalidBuildConfig);
        }
        validate_source_surfels(surfels)?;

        let source_surfels = surfels.to_vec();
        let mut tree = Self {
            ordered_source_indices: (0..surfels.len()).collect(),
            source_surfels,
            nodes: Vec::new(),
            root: 0,
        };
        let root = tree.build_node(0, surfels.len(), 0, config);
        tree.root = root;
        Ok(tree)
    }

    pub fn input_count(&self) -> usize {
        self.source_surfels.len()
    }

    pub fn cluster_count(&self) -> usize {
        self.nodes.len()
    }

    /// Replaces the source snapshot and recomputes every node's conservative metadata
    /// without rebuilding or re-sorting the hierarchy.
    ///
    /// The source count must remain unchanged. The existing spatial partition is retained,
    /// so this is appropriate for coherent deformation and rigid per-surfel edits; callers
    /// should rebuild the tree after topology changes or large deformations that make the
    /// original partition spatially unrepresentative. Invalid input leaves the tree intact.
    pub fn refit(&mut self, surfels: &[Surfel]) -> Result<(), VisibilityError> {
        let expected = self.source_surfels.len();
        if surfels.len() != expected {
            return Err(VisibilityError::SourceCountMismatch {
                expected,
                actual: surfels.len(),
            });
        }
        validate_source_surfels(surfels)?;

        self.source_surfels.copy_from_slice(surfels);
        for node_index in (0..self.nodes.len()).rev() {
            let node = self.nodes[node_index];
            let start = node.source_start;
            let end = start + node.source_count;
            let metadata = cluster_metadata(
                &self.source_surfels,
                &self.ordered_source_indices[start..end],
            );
            let node = &mut self.nodes[node_index];
            node.representative = metadata.representative;
            node.support_radius = metadata.support_radius;
            node.normal_cone_cos = metadata.normal_cone_cos;
            node.uniform_material = metadata.uniform_material;
            node.first_source_index = metadata.first_source_index;
            node.bounds_minimum = metadata.minimum;
            node.bounds_maximum = metadata.maximum;
        }
        Ok(())
    }

    pub fn select(
        &self,
        view: VisibilityView,
        config: SelectionConfig,
    ) -> Result<SelectionResult, VisibilityError> {
        self.select_internal(view, config, false)
    }

    /// Runs the same selector while collecting per-depth first-failure diagnostics.
    /// Keep this separate from timed selection benchmarks.
    pub fn select_with_diagnostics(
        &self,
        view: VisibilityView,
        config: SelectionConfig,
    ) -> Result<SelectionResult, VisibilityError> {
        self.select_internal(view, config, true)
    }

    fn select_internal(
        &self,
        view: VisibilityView,
        config: SelectionConfig,
        collect_diagnostics: bool,
    ) -> Result<SelectionResult, VisibilityError> {
        if !view.is_valid() {
            return Err(VisibilityError::InvalidView);
        }
        if !config.maximum_proxy_coverage_error_pixels.is_finite()
            || config.maximum_proxy_coverage_error_pixels <= 0.0
            || !config.minimum_normal_cosine.is_finite()
            || !(0.0..=1.0).contains(&config.minimum_normal_cosine)
            || !config.maximum_depth_span_world_units.is_finite()
            || config.maximum_depth_span_world_units <= 0.0
            || !config.silhouette_guard_cosine.is_finite()
            || !(0.0..1.0).contains(&config.silhouette_guard_cosine)
        {
            return Err(VisibilityError::InvalidSelectionConfig);
        }

        let mut stats = VisibilityStats {
            input_surfels: self.source_surfels.len(),
            ..VisibilityStats::default()
        };
        let mut selected = Vec::with_capacity(self.source_surfels.len());
        self.select_node(
            self.root,
            view,
            config,
            collect_diagnostics,
            &mut stats,
            &mut selected,
        );
        selected.sort_by_key(|(source_index, _)| *source_index);
        let surfels: Vec<Surfel> = selected.into_iter().map(|(_, surfel)| surfel).collect();
        stats.output_surfels = surfels.len();
        Ok(SelectionResult { surfels, stats })
    }

    fn build_node(
        &mut self,
        source_start: usize,
        source_end: usize,
        depth: u8,
        config: ClusterBuildConfig,
    ) -> usize {
        let metadata = cluster_metadata(
            &self.source_surfels,
            &self.ordered_source_indices[source_start..source_end],
        );
        let node_index = self.nodes.len();
        self.nodes.push(ClusterNode {
            source_start,
            source_count: source_end - source_start,
            left: None,
            right: None,
            representative: metadata.representative,
            support_radius: metadata.support_radius,
            normal_cone_cos: metadata.normal_cone_cos,
            uniform_material: metadata.uniform_material,
            first_source_index: metadata.first_source_index,
            bounds_minimum: metadata.minimum,
            bounds_maximum: metadata.maximum,
            depth,
        });

        if source_end - source_start <= config.leaf_capacity || depth >= config.max_depth {
            return node_index;
        }

        let axis = longest_axis(metadata.minimum, metadata.maximum);
        let source = &self.source_surfels;
        self.ordered_source_indices[source_start..source_end].sort_by(|left, right| {
            coordinate(source[*left].position, axis)
                .total_cmp(&coordinate(source[*right].position, axis))
                .then_with(|| left.cmp(right))
        });
        let middle = source_start + (source_end - source_start) / 2;
        let left = self.build_node(source_start, middle, depth + 1, config);
        let right = self.build_node(middle, source_end, depth + 1, config);
        self.nodes[node_index].left = Some(left);
        self.nodes[node_index].right = Some(right);
        node_index
    }

    /// Returns true when a node contains source surfels that are individually
    /// outside the viewport. Such a node must subdivide before proxy collapse,
    /// otherwise off-screen sources can be retained as visible representatives.
    fn cluster_contains_offscreen_sources(&self, node: ClusterNode, view: VisibilityView) -> bool {
        let start = node.source_start;
        let end = start + node.source_count;
        self.ordered_source_indices[start..end]
            .iter()
            .any(|&source_index| {
                let source = self.source_surfels[source_index];
                !view.sphere_is_visible(source.position, source.radius)
            })
    }

    /// Selects a variable number of real source surfels using deterministic
    /// farthest-point coverage. Each iteration adds the source surfel with the
    /// largest remaining footprint gap until the bound is met or the proxy cap
    /// is reached. Every proxy is an unchanged source surfel.
    fn cluster_representatives_and_error(
        &self,
        node: ClusterNode,
        view: VisibilityView,
        maximum_error_pixels: f32,
    ) -> (Vec<(usize, Surfel)>, f32) {
        let source_range = node.source_start..node.source_start + node.source_count;
        let projection_scale = view.projection_scale.abs();
        let mut projected = Vec::with_capacity(node.source_count);
        for order_index in source_range {
            let source_index = self.ordered_source_indices[order_index];
            let source = self.source_surfels[source_index];
            let Some((screen_x, screen_y)) = view.screen_pixel_center(source.position) else {
                return (Vec::new(), f32::INFINITY);
            };
            let radius_pixels = source.radius * projection_scale;
            if !radius_pixels.is_finite() {
                return (Vec::new(), f32::INFINITY);
            }
            projected.push((source_index, screen_x, screen_y, radius_pixels));
        }

        if projected.len() < 2 {
            return (Vec::new(), f32::INFINITY);
        }

        // Seed with the source nearest the center of the projected bounds. This
        // avoids an arbitrary edge-biased start while retaining deterministic ties.
        let minimum_x = projected
            .iter()
            .map(|entry| entry.1)
            .fold(f32::INFINITY, f32::min);
        let maximum_x = projected
            .iter()
            .map(|entry| entry.1)
            .fold(f32::NEG_INFINITY, f32::max);
        let minimum_y = projected
            .iter()
            .map(|entry| entry.2)
            .fold(f32::INFINITY, f32::min);
        let maximum_y = projected
            .iter()
            .map(|entry| entry.2)
            .fold(f32::NEG_INFINITY, f32::max);
        let center_x = minimum_x + (maximum_x - minimum_x) * 0.5;
        let center_y = minimum_y + (maximum_y - minimum_y) * 0.5;
        let first = projected
            .iter()
            .copied()
            .min_by(|left, right| {
                let left_distance = (left.1 - center_x).hypot(left.2 - center_y);
                let right_distance = (right.1 - center_x).hypot(right.2 - center_y);
                left_distance
                    .total_cmp(&right_distance)
                    .then_with(|| left.0.cmp(&right.0))
            })
            .unwrap();

        let maximum_representatives =
            MAX_CLUSTER_REPRESENTATIVES.min(node.source_count.saturating_sub(1));
        let mut representatives = Vec::with_capacity(maximum_representatives);
        representatives.push((first.0, self.source_surfels[first.0]));

        // nearest_gaps[i] is a conservative upper bound from source i's complete
        // footprint to the guaranteed center pixel of its nearest selected proxy.
        let mut nearest_gaps = projected
            .iter()
            .copied()
            .map(|source| projected_footprint_gap(source, first))
            .collect::<Vec<_>>();
        if nearest_gaps.iter().any(|gap| !gap.is_finite()) {
            return (Vec::new(), f32::INFINITY);
        }

        loop {
            let mut worst_index = 0;
            for candidate_index in 1..nearest_gaps.len() {
                let candidate_gap = nearest_gaps[candidate_index];
                let worst_gap = nearest_gaps[worst_index];
                if candidate_gap > worst_gap
                    || (candidate_gap == worst_gap
                        && projected[candidate_index].0 < projected[worst_index].0)
                {
                    worst_index = candidate_index;
                }
            }

            let maximum_uncovered_gap = nearest_gaps[worst_index];
            if maximum_uncovered_gap <= maximum_error_pixels {
                return (representatives, maximum_uncovered_gap);
            }
            if representatives.len() >= maximum_representatives {
                return (representatives, maximum_uncovered_gap);
            }

            let next = projected[worst_index];
            representatives.push((next.0, self.source_surfels[next.0]));
            for (index, source) in projected.iter().copied().enumerate() {
                let candidate_gap = projected_footprint_gap(source, next);
                if !candidate_gap.is_finite() {
                    return (Vec::new(), f32::INFINITY);
                }
                nearest_gaps[index] = nearest_gaps[index].min(candidate_gap);
            }
        }
    }

    fn select_node(
        &self,
        node_index: usize,
        view: VisibilityView,
        config: SelectionConfig,
        collect_diagnostics: bool,
        stats: &mut VisibilityStats,
        selected: &mut Vec<(usize, Surfel)>,
    ) {
        let node = self.nodes[node_index];
        stats.visited_clusters += 1;

        if !view.sphere_is_visible(node.representative.position, node.support_radius) {
            stats.culled_clusters += 1;
            stats.culled_surfels += node.source_count;
            if collect_diagnostics {
                rejection_stats_for_depth(&mut stats.rejections_by_depth, node.depth).culled += 1;
            }
            return;
        }

        let mut representatives = None;
        let mut proxy_coverage_error_pixels = None;
        let mut rejection = view.cluster_rejection_reason(&node, config);
        if rejection.is_none() && self.cluster_contains_offscreen_sources(node, view) {
            rejection = Some(RejectionReason::PartiallyOffscreen);
        }
        if rejection.is_none() {
            let (candidate_representatives, coverage_error) = self
                .cluster_representatives_and_error(
                    node,
                    view,
                    config.maximum_proxy_coverage_error_pixels,
                );
            proxy_coverage_error_pixels = Some(coverage_error);
            if coverage_error <= config.maximum_proxy_coverage_error_pixels {
                representatives = Some(candidate_representatives);
            } else {
                rejection = Some(RejectionReason::ProxyCoverageError);
            }
        }
        if collect_diagnostics {
            let depth_stats = rejection_stats_for_depth(&mut stats.rejections_by_depth, node.depth);
            depth_stats.visited += 1;
            depth_stats.maximum_depth_span_world_units = depth_stats
                .maximum_depth_span_world_units
                .max(view.cluster_depth_span(&node));
            if let Some(error) = proxy_coverage_error_pixels {
                depth_stats.maximum_proxy_coverage_error_pixels =
                    depth_stats.maximum_proxy_coverage_error_pixels.max(error);
            }
            depth_stats.minimum_normal_cone_cosine = depth_stats
                .minimum_normal_cone_cosine
                .min(node.normal_cone_cos);
            depth_stats.maximum_normal_cone_cosine = depth_stats
                .maximum_normal_cone_cosine
                .max(node.normal_cone_cos);
            if let Some(reason) = rejection {
                record_rejection(depth_stats, reason);
            } else {
                depth_stats.accepted += 1;
            }
        }
        if rejection.is_none() {
            selected.extend(representatives.unwrap_or_default());
            stats.collapsed_clusters += 1;
            stats.represented_surfels += node.source_count;
            return;
        }

        match (node.left, node.right) {
            (Some(left), Some(right)) => {
                self.select_node(left, view, config, collect_diagnostics, stats, selected);
                self.select_node(right, view, config, collect_diagnostics, stats, selected);
            }
            _ => {
                for order_index in node.source_start..node.source_start + node.source_count {
                    let source_index = self.ordered_source_indices[order_index];
                    let surfel = self.source_surfels[source_index];
                    if view.sphere_is_visible(surfel.position, surfel.radius) {
                        selected.push((source_index, surfel));
                    } else {
                        stats.culled_surfels += 1;
                    }
                }
            }
        }
    }
}

fn rejection_stats_for_depth(
    stats: &mut Vec<DepthRejectionStats>,
    depth: u8,
) -> &mut DepthRejectionStats {
    while stats.len() <= depth as usize {
        stats.push(DepthRejectionStats {
            depth: stats.len() as u8,
            minimum_normal_cone_cosine: 1.0,
            maximum_normal_cone_cosine: -1.0,
            ..DepthRejectionStats::default()
        });
    }
    &mut stats[depth as usize]
}

fn record_rejection(stats: &mut DepthRejectionStats, reason: RejectionReason) {
    match reason {
        RejectionReason::CollapseDisabled => stats.collapse_disabled += 1,
        RejectionReason::DepthSpan => stats.depth_span += 1,
        RejectionReason::TooFewSources => stats.too_few_sources += 1,
        RejectionReason::MaterialMismatch => stats.material_mismatch += 1,
        RejectionReason::NormalCone => stats.normal_cone += 1,
        RejectionReason::PartiallyOffscreen => stats.partially_offscreen += 1,
        RejectionReason::ProxyCoverageError => stats.proxy_coverage_error += 1,
        RejectionReason::Silhouette => stats.silhouette += 1,
        RejectionReason::InvalidRepresentativeNormal => {
            stats.invalid_representative_normal += 1;
        }
    }
}

fn validate_source_surfels(surfels: &[Surfel]) -> Result<(), VisibilityError> {
    for (index, surfel) in surfels.iter().enumerate() {
        if !surfel.position.x.is_finite()
            || !surfel.position.y.is_finite()
            || !surfel.position.z.is_finite()
            || !surfel.normal.x.is_finite()
            || !surfel.normal.y.is_finite()
            || !surfel.normal.z.is_finite()
            || surfel.normal.normalized().is_none()
            || !surfel.radius.is_finite()
            || surfel.radius <= 0.0
        {
            return Err(VisibilityError::InvalidSurfel { index });
        }
    }
    Ok(())
}

struct ClusterMetadata {
    representative: Surfel,
    support_radius: f32,
    normal_cone_cos: f32,
    uniform_material: bool,
    first_source_index: usize,
    minimum: Vec3,
    maximum: Vec3,
}

fn cluster_metadata(source: &[Surfel], indices: &[usize]) -> ClusterMetadata {
    let first = source[indices[0]];
    let mut position_sum = Vec3::ZERO;
    let mut normal_sum = Vec3::ZERO;
    let mut minimum = first.position;
    let mut maximum = first.position;
    let mut uniform_material = true;
    let mut first_source_index = indices[0];

    for &source_index in indices {
        let surfel = source[source_index];
        let normal = surfel.normal.normalized().unwrap_or(first.normal);
        position_sum = position_sum + surfel.position;
        normal_sum = normal_sum + normal;
        minimum = Vec3::new(
            minimum.x.min(surfel.position.x),
            minimum.y.min(surfel.position.y),
            minimum.z.min(surfel.position.z),
        );
        maximum = Vec3::new(
            maximum.x.max(surfel.position.x),
            maximum.y.max(surfel.position.y),
            maximum.z.max(surfel.position.z),
        );
        uniform_material &= surfel.material_id == first.material_id;
        first_source_index = first_source_index.min(source_index);
    }

    let center = position_sum / indices.len() as f32;
    let average_normal = normal_sum.normalized();
    let normal_axis = average_normal.unwrap_or_else(|| {
        first
            .normal
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
    });
    let normal_cone_cos = average_normal.map_or(-1.0, |_| {
        indices
            .iter()
            .map(|&index| {
                source[index]
                    .normal
                    .normalized()
                    .unwrap_or(normal_axis)
                    .dot(normal_axis)
                    .clamp(-1.0, 1.0)
            })
            .fold(1.0, f32::min)
    });
    let support_radius = indices
        .iter()
        .map(|&index| {
            let surfel = source[index];
            (surfel.position - center).length() + surfel.radius
        })
        .fold(0.0, f32::max);

    // Do not sum source disk areas: nearby source disks overlap, so that
    // would count the same raster footprint repeatedly and create an oversized
    // representative. A proxy must never be larger than the largest source disk
    // in its subgroup. The separate support_radius remains the conservative
    // envelope for cluster culling and acceptance.
    let representative_radius = indices
        .iter()
        .map(|&index| source[index].radius)
        .fold(0.0, f32::max);

    ClusterMetadata {
        representative: Surfel {
            position: center,
            normal: normal_axis,
            radius: representative_radius,
            material_id: first.material_id,
        },
        support_radius,
        normal_cone_cos,
        uniform_material,
        first_source_index,
        minimum,
        maximum,
    }
}

fn longest_axis(minimum: Vec3, maximum: Vec3) -> usize {
    let extent = maximum - minimum;
    if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    }
}

fn coordinate(position: Vec3, axis: usize) -> f32 {
    match axis {
        0 => position.x,
        1 => position.y,
        _ => position.z,
    }
}

/// Matches the renderer/shader Euler order: X, then Y, then Z.
fn rotate_euler(value: Vec3, angle: Vec3) -> Vec3 {
    let (sin_x, cos_x) = angle.x.sin_cos();
    let (sin_y, cos_y) = angle.y.sin_cos();
    let (sin_z, cos_z) = angle.z.sin_cos();

    let rotated_x = Vec3::new(
        value.x,
        cos_x * value.y - sin_x * value.z,
        sin_x * value.y + cos_x * value.z,
    );
    let rotated_y = Vec3::new(
        cos_y * rotated_x.x + sin_y * rotated_x.z,
        rotated_x.y,
        -sin_y * rotated_x.x + cos_y * rotated_x.z,
    );
    Vec3::new(
        cos_z * rotated_y.x - sin_z * rotated_y.y,
        sin_z * rotated_y.x + cos_z * rotated_y.y,
        rotated_y.z,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityError, VisibilityView,
    };
    use crate::geometry::{implicit::Vec3, sampling::Surfel};

    fn surfel(position: Vec3, normal: Vec3, radius: f32, material_id: u32) -> Surfel {
        Surfel {
            position,
            normal,
            radius,
            material_id,
        }
    }

    fn view() -> VisibilityView {
        VisibilityView::new(
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 10.0),
            0.05,
            20.0,
            800,
            600,
        )
    }

    fn build_config(leaf_capacity: usize) -> ClusterBuildConfig {
        ClusterBuildConfig {
            leaf_capacity,
            max_depth: 20,
        }
    }

    #[test]
    fn empty_and_invalid_inputs_are_rejected() {
        assert_eq!(
            SurfelClusterTree::build(&[], ClusterBuildConfig::default()).err(),
            Some(VisibilityError::EmptyInput)
        );
        let invalid = [surfel(Vec3::ZERO, Vec3::ZERO, 0.1, 1)];
        assert_eq!(
            SurfelClusterTree::build(&invalid, ClusterBuildConfig::default()).err(),
            Some(VisibilityError::InvalidSurfel { index: 0 })
        );
    }

    #[test]
    fn refit_updates_source_data_and_matches_a_fresh_tree() {
        let source: Vec<Surfel> = (0..32)
            .map(|index| {
                surfel(
                    Vec3::new((index % 8) as f32 * 0.004, (index / 8) as f32 * 0.004, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    0.001,
                    5,
                )
            })
            .collect();
        let mut updated = source.clone();
        let updated_normal = Vec3::new(0.1, 0.0, 0.995).normalized().unwrap();
        for item in &mut updated {
            item.position = item.position + Vec3::new(0.02, -0.01, 0.03);
            item.normal = updated_normal;
            item.radius = 0.0015;
            item.material_id = 7;
        }

        let build = build_config(4);
        let mut refitted_tree = SurfelClusterTree::build(&source, build).unwrap();
        let original_cluster_count = refitted_tree.cluster_count();
        refitted_tree.refit(&updated).unwrap();

        assert_eq!(refitted_tree.input_count(), updated.len());
        assert_eq!(refitted_tree.cluster_count(), original_cluster_count);

        let selection_config = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 24.0,
            minimum_normal_cosine: 0.9,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };
        let refitted = refitted_tree.select(view(), selection_config).unwrap();
        let rebuilt_tree = SurfelClusterTree::build(&updated, build).unwrap();
        let rebuilt = rebuilt_tree.select(view(), selection_config).unwrap();

        assert_eq!(refitted.surfels, rebuilt.surfels);
        assert_eq!(
            refitted.stats.collapsed_clusters,
            rebuilt.stats.collapsed_clusters
        );
        assert_eq!(
            refitted.stats.represented_surfels,
            rebuilt.stats.represented_surfels
        );
        assert!(!refitted.surfels.is_empty());
        assert!(refitted.surfels.len() < updated.len());
        assert!(refitted.surfels.iter().all(|item| updated.contains(item)));
        assert!(refitted.surfels.iter().all(|item| item.material_id == 7));
        assert!(refitted.surfels.iter().all(|item| item.radius == 0.0015));
    }

    #[test]
    fn refit_rejects_invalid_or_different_sized_input_without_mutating_the_tree() {
        let source: Vec<Surfel> = (0..20)
            .map(|index| {
                surfel(
                    Vec3::new(index as f32 * 0.002, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    0.001,
                    3,
                )
            })
            .collect();
        let mut tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let selection_config = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 24.0,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };
        let before = tree.select(view(), selection_config).unwrap();

        assert_eq!(
            tree.refit(&source[..source.len() - 1]),
            Err(VisibilityError::SourceCountMismatch {
                expected: source.len(),
                actual: source.len() - 1,
            })
        );

        let mut invalid = source.clone();
        invalid[7].radius = f32::NAN;
        assert_eq!(
            tree.refit(&invalid),
            Err(VisibilityError::InvalidSurfel { index: 7 })
        );
        assert_eq!(tree.select(view(), selection_config).unwrap(), before);
    }

    #[test]
    fn rejection_diagnostics_count_first_failure_at_each_visited_depth() {
        let source: Vec<Surfel> = (0..16)
            .map(|index| {
                surfel(
                    Vec3::new(index as f32 * 0.001, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    0.001,
                    if index % 2 == 0 { 1 } else { 2 },
                )
            })
            .collect();
        // Keep this mixed-material fixture above the thirteen-source collapse
        // minimum so material mismatch remains the first failing gate.
        let tree = SurfelClusterTree::build(&source, build_config(16)).unwrap();
        let normal = tree.select(view(), SelectionConfig::default()).unwrap();
        assert!(normal.stats.rejections_by_depth.is_empty());

        let result = tree
            .select_with_diagnostics(view(), SelectionConfig::default())
            .unwrap();

        assert_eq!(result.stats.visited_clusters, 1);
        assert_eq!(result.stats.collapsed_clusters, 0);
        assert_eq!(result.stats.rejections_by_depth.len(), 1);
        let root = result.stats.rejections_by_depth[0];
        assert_eq!(root.depth, 0);
        assert_eq!(root.visited, 1);
        assert_eq!(root.material_mismatch, 1);
        assert_eq!(root.depth_span, 0);
        assert_eq!(root.normal_cone, 0);
        assert_eq!(root.proxy_coverage_error, 0);
        assert_eq!(root.silhouette, 0);
        // This synthetic fixture is planar and front-facing: its view-space
        // depth span is exactly zero and its normal cone is perfectly coherent.
        assert_eq!(root.maximum_depth_span_world_units, 0.0);
        assert_eq!(root.maximum_proxy_coverage_error_pixels, 0.0);
        assert_eq!(root.minimum_normal_cone_cosine, 1.0);
        assert_eq!(root.maximum_normal_cone_cosine, 1.0);
    }

    #[test]
    fn fixed_density_mode_preserves_every_visible_source_surfel_and_order() {
        let source: Vec<Surfel> = (0..4)
            .flat_map(|y| {
                (0..5).map(move |x| {
                    surfel(
                        Vec3::new(x as f32 * 0.006, y as f32 * 0.006, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        0.002,
                        1,
                    )
                })
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(32)).unwrap();
        let result = tree
            .select_with_diagnostics(
                view(),
                SelectionConfig {
                    maximum_proxy_coverage_error_pixels: 100.0,
                    maximum_depth_span_world_units: 0.5,
                    enable_cluster_collapse: false,
                    ..SelectionConfig::default()
                },
            )
            .unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.output_surfels, source.len());
        assert_eq!(result.stats.collapsed_clusters, 0);
        assert_eq!(result.stats.culled_surfels, 0);
        assert_eq!(result.stats.rejections_by_depth[0].collapse_disabled, 1);
    }

    #[test]
    fn subpixel_planar_uniform_material_cluster_uses_one_source_proxy() {
        let source: Vec<Surfel> = (0..4)
            .flat_map(|y| {
                (0..5).map(move |x| {
                    surfel(
                        Vec3::new(x as f32 * 0.006, -(y as f32) * 0.006, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        0.002,
                        7,
                    )
                })
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels.len(), 1);
        assert_eq!(result.stats.collapsed_clusters, 1);
        assert_eq!(result.stats.represented_surfels, source.len());
        assert!(result.surfels.iter().all(|item| item.material_id == 7));
        assert!(result.surfels.iter().all(|item| item.radius == 0.002));
        assert!(result.surfels.iter().all(|item| source.contains(item)));
        for (index, item) in result.surfels.iter().enumerate() {
            assert!(!result.surfels[..index].contains(item));
        }

        let representative_pixel = view()
            .screen_pixel_center(result.surfels[0].position)
            .unwrap();
        assert!(source.iter().all(|item| {
            view().screen_pixel_center(item.position) == Some(representative_pixel)
        }));
    }

    #[test]
    fn dense_planar_cluster_uses_proxy_coverage_error_instead_of_total_patch_diameter() {
        let source: Vec<Surfel> = (0..4)
            .flat_map(|y| {
                (0..5).map(move |x| {
                    surfel(
                        Vec3::new(x as f32 * 0.006, -(y as f32) * 0.006, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        0.002,
                        7,
                    )
                })
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(32)).unwrap();
        let selection = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 0.25,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };

        let support_diameter_pixels =
            2.0 * tree.nodes[tree.root].support_radius * view().projection_scale.abs();
        assert!(support_diameter_pixels > selection.maximum_proxy_coverage_error_pixels);

        let result = tree.select_with_diagnostics(view(), selection).unwrap();
        assert_eq!(result.stats.collapsed_clusters, 1);
        assert_eq!(result.surfels.len(), 1);
        assert_eq!(result.stats.represented_surfels, source.len());
        assert_eq!(result.stats.rejections_by_depth[0].proxy_coverage_error, 0);
        assert!(
            result.stats.rejections_by_depth[0].maximum_proxy_coverage_error_pixels
                <= selection.maximum_proxy_coverage_error_pixels
        );
        assert!(
            result
                .surfels
                .iter()
                .all(|representative| source.contains(representative))
        );
    }

    #[test]
    fn adaptive_proxy_count_grows_to_cover_isolated_source_footprints() {
        let mut source: Vec<Surfel> = (0..18)
            .map(|index| {
                surfel(
                    Vec3::new(index as f32 * 0.001, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    0.001,
                    7,
                )
            })
            .collect();
        source.push(surfel(
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            0.001,
            7,
        ));
        source.push(surfel(
            Vec3::new(1.5, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            0.001,
            7,
        ));
        let tree = SurfelClusterTree::build(&source, build_config(32)).unwrap();
        let selection = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 0.25,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };

        let result = tree.select_with_diagnostics(view(), selection).unwrap();
        assert_eq!(result.stats.collapsed_clusters, 1);
        assert!(result.surfels.len() > 1);
        assert!(result.surfels.len() < source.len());
        assert_eq!(result.stats.represented_surfels, source.len());
        assert!(
            result.stats.rejections_by_depth[0].maximum_proxy_coverage_error_pixels
                <= selection.maximum_proxy_coverage_error_pixels
        );
        assert!(
            result
                .surfels
                .iter()
                .all(|representative| source.contains(representative))
        );
    }

    #[test]
    fn variable_proxy_cover_uses_more_than_twelve_representatives_when_needed() {
        let source: Vec<Surfel> = (0..8)
            .flat_map(|y| {
                (0..10).map(move |x| {
                    surfel(
                        Vec3::new(x as f32 * 0.05, -(y as f32) * 0.05, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        0.001,
                        7,
                    )
                })
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(128)).unwrap();
        let selection = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 1.0,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };

        let result = tree.select_with_diagnostics(view(), selection).unwrap();
        assert_eq!(result.stats.collapsed_clusters, 1);
        assert!(result.surfels.len() > 12);
        assert!(result.surfels.len() < source.len());
        assert_eq!(result.stats.represented_surfels, source.len());
        assert!(
            result.stats.rejections_by_depth[0].maximum_proxy_coverage_error_pixels
                <= selection.maximum_proxy_coverage_error_pixels
        );
        assert!(
            result
                .surfels
                .iter()
                .all(|representative| source.contains(representative))
        );
    }

    #[test]
    fn proxy_limit_rejects_collapse_when_coverage_error_remains() {
        let source: Vec<Surfel> = (0..8)
            .flat_map(|y| {
                (0..10).map(move |x| {
                    surfel(
                        Vec3::new(x as f32 * 0.1, -(y as f32) * 0.1, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                        0.001,
                        7,
                    )
                })
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(128)).unwrap();
        let selection = SelectionConfig {
            maximum_proxy_coverage_error_pixels: 1.0,
            maximum_depth_span_world_units: 0.5,
            ..SelectionConfig::default()
        };

        let result = tree.select_with_diagnostics(view(), selection).unwrap();
        assert_eq!(result.stats.collapsed_clusters, 0);
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.rejections_by_depth[0].proxy_coverage_error, 1);
        assert!(
            result.stats.rejections_by_depth[0].maximum_proxy_coverage_error_pixels
                > selection.maximum_proxy_coverage_error_pixels
        );
    }

    #[test]
    fn clusters_with_fewer_than_thirteen_sources_remain_at_full_density() {
        let source: Vec<Surfel> = (0..12)
            .map(|index| {
                surfel(
                    Vec3::new(index as f32 * 0.002, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    0.001,
                    1,
                )
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(12)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.collapsed_clusters, 0);
    }

    #[test]
    fn mixed_material_cluster_is_never_collapsed() {
        let source = [
            surfel(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 0.002, 1),
            surfel(
                Vec3::new(0.004, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.002,
                2,
            ),
        ];
        let tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.collapsed_clusters, 0);
    }

    #[test]
    fn normal_discontinuity_prevents_collapse() {
        let source = [
            surfel(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 0.002, 1),
            surfel(
                Vec3::new(0.004, 0.0, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
                0.002,
                1,
            ),
        ];
        let tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.collapsed_clusters, 0);
    }

    #[test]
    fn depth_discontinuity_prevents_cluster_collapse() {
        let source = [
            surfel(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 0.002, 1),
            surfel(
                Vec3::new(0.004, 0.0, 0.02),
                Vec3::new(0.0, 0.0, 1.0),
                0.002,
                1,
            ),
        ];
        let tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.collapsed_clusters, 0);
    }

    #[test]
    fn silhouette_guard_keeps_tangent_facing_clusters_at_full_density() {
        let source: Vec<Surfel> = (0..8)
            .map(|index| {
                surfel(
                    Vec3::new(index as f32 * 0.001, 0.0, 0.0),
                    Vec3::new(1.0, 0.0, 0.0),
                    0.001,
                    1,
                )
            })
            .collect();
        let tree = SurfelClusterTree::build(&source, build_config(16)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.collapsed_clusters, 0);
    }

    #[test]
    fn offscreen_cluster_is_pruned_without_affecting_visible_cluster() {
        let mut source = vec![
            surfel(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 0.02, 1),
            surfel(Vec3::new(0.05, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 0.02, 1),
        ];
        for index in 0..16 {
            source.push(surfel(
                Vec3::new(50.0 + index as f32 * 0.01, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.02,
                1,
            ));
        }
        let tree = SurfelClusterTree::build(&source, build_config(2)).unwrap();
        let result = tree
            .select_with_diagnostics(
                view(),
                SelectionConfig {
                    maximum_proxy_coverage_error_pixels: 0.1,
                    ..SelectionConfig::default()
                },
            )
            .unwrap();
        assert_eq!(result.surfels.len(), 2);
        assert!(result.stats.culled_clusters > 0);
        assert_eq!(result.stats.culled_surfels, 16);
        assert_eq!(result.stats.rejections_by_depth[0].partially_offscreen, 1);
    }

    #[test]
    fn clusters_behind_the_near_plane_are_pruned_conservatively() {
        let source = [
            surfel(Vec3::new(0.0, 0.0, 9.98), Vec3::new(0.0, 0.0, 1.0), 0.01, 1),
            surfel(
                Vec3::new(0.01, 0.0, 9.98),
                Vec3::new(0.0, 0.0, 1.0),
                0.01,
                1,
            ),
        ];
        let tree = SurfelClusterTree::build(&source, build_config(4)).unwrap();
        let result = tree.select(view(), SelectionConfig::default()).unwrap();
        assert!(result.surfels.is_empty());
        assert_eq!(result.stats.culled_surfels, source.len());
    }

    #[test]
    fn invalid_view_and_thresholds_are_rejected() {
        let source = [surfel(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 0.01, 1)];
        let tree = SurfelClusterTree::build(&source, ClusterBuildConfig::default()).unwrap();
        let mut invalid_view = view();
        invalid_view.viewport_width = 0;
        assert_eq!(
            tree.select(invalid_view, SelectionConfig::default()).err(),
            Some(VisibilityError::InvalidView)
        );
        assert_eq!(
            tree.select(
                view(),
                SelectionConfig {
                    maximum_proxy_coverage_error_pixels: 0.0,
                    ..SelectionConfig::default()
                }
            )
            .err(),
            Some(VisibilityError::InvalidSelectionConfig)
        );
        assert_eq!(
            tree.select(
                view(),
                SelectionConfig {
                    maximum_depth_span_world_units: 0.0,
                    ..SelectionConfig::default()
                }
            )
            .err(),
            Some(VisibilityError::InvalidSelectionConfig)
        );
    }

    #[test]
    fn overflowing_proxy_coverage_calculation_fails_open_without_culling() {
        let source: Vec<Surfel> = (0..20)
            .map(|_| surfel(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), 4.0, 1))
            .collect();
        let tree = SurfelClusterTree::build(&source, ClusterBuildConfig::default()).unwrap();
        let mut extreme_view = view();
        extreme_view.projection_scale = f32::MAX;
        let result = tree
            .select_with_diagnostics(extreme_view, SelectionConfig::default())
            .unwrap();
        assert_eq!(result.surfels, source);
        assert_eq!(result.stats.culled_surfels, 0);
        assert_eq!(result.stats.collapsed_clusters, 0);
        assert_eq!(result.stats.rejections_by_depth[0].proxy_coverage_error, 1);
        assert!(
            result.stats.rejections_by_depth[0]
                .maximum_proxy_coverage_error_pixels
                .is_infinite()
        );
    }

    #[test]
    fn selection_remains_in_source_order_after_spatial_partitioning() {
        let source = [
            surfel(
                Vec3::new(0.04, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.001,
                1,
            ),
            surfel(
                Vec3::new(-0.04, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.001,
                1,
            ),
            surfel(
                Vec3::new(0.02, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.001,
                1,
            ),
            surfel(
                Vec3::new(-0.02, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                0.001,
                1,
            ),
        ];
        let tree = SurfelClusterTree::build(&source, build_config(2)).unwrap();
        let result = tree
            .select(
                view(),
                SelectionConfig {
                    maximum_proxy_coverage_error_pixels: 0.0001,
                    ..SelectionConfig::default()
                },
            )
            .unwrap();
        assert_eq!(result.surfels, source);
    }
}
