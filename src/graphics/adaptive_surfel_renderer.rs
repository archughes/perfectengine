use std::collections::BTreeMap;

use sdl2::{render::TextureCreator, video::WindowContext};

use crate::{
    geometry::{
        demo::demo_material_table,
        implicit::Vec3,
        sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig, Surfel},
        scene::ProceduralScene,
        visibility::{
            ClusterBuildConfig, SelectionConfig, SurfelClusterTree, VisibilityStats, VisibilityView,
        },
    },
    graphics::surfel_renderer::{
        MaterialRenderSurfel, RenderSurfel, SurfelRenderer, SurfelVec3, resolve_material_surfels,
    },
    types::{
        hud::HudState,
        light::{Light, LightingModel},
        material::MaterialId,
        pixel::Pixel,
        renderer::{Renderer, RendererDiagnostics},
        view_state::ViewState,
    },
};

/// Experimental CPU runtime that evaluates the Phase 12 hierarchy every frame.
/// It is selected only by renderer=surfel-adaptive-cpu; the fixed-density CPU
/// and native WGPU renderers remain separate and unchanged.
pub struct AdaptiveSurfelRenderer<'a> {
    inner: SurfelRenderer<'a>,
    selector: AdaptiveSurfelSelector,
    source_surfels: Vec<RenderSurfel>,
    viewport_width: u32,
    viewport_height: u32,
    reported_scene: bool,
    procedural_scene: Option<ProceduralSceneRuntime>,
}

struct ProceduralSceneRuntime {
    scene: ProceduralScene,
    sampler: AdaptiveSurfelSampler,
    bounds: Aabb,
    build_config: ClusterBuildConfig,
    fallback_surfels: Vec<RenderSurfel>,
}

impl<'a> AdaptiveSurfelRenderer<'a> {
    pub fn new(
        canvas: sdl2::render::Canvas<sdl2::video::Window>,
        texture_creator: &'a TextureCreator<WindowContext>,
        initial_surfels: &[RenderSurfel],
        legacy_teapot_lighting: bool,
    ) -> Self {
        let (viewport_width, viewport_height) = canvas.output_size().unwrap_or((1, 1));
        let inner = if legacy_teapot_lighting {
            SurfelRenderer::new_legacy_lighting(canvas, texture_creator, Vec::new())
        } else {
            SurfelRenderer::new(canvas, texture_creator, Vec::new())
        };
        let mut renderer = Self {
            inner,
            selector: AdaptiveSurfelSelector::new(),
            source_surfels: Vec::new(),
            viewport_width,
            viewport_height,
            reported_scene: false,
            procedural_scene: None,
        };
        renderer.source_surfels.extend_from_slice(initial_surfels);
        renderer.rebuild_selector();
        renderer
    }

    fn rebuild_selector(&mut self) {
        self.selector.set_source(&self.source_surfels);
        self.reported_scene = false;
    }

    fn append_surfels(&mut self, surfels: impl IntoIterator<Item = RenderSurfel>) {
        self.source_surfels.extend(surfels);
        self.rebuild_selector();
    }
}

impl Renderer<'_> for AdaptiveSurfelRenderer<'_> {
    fn set_lighting_model(&mut self, model: LightingModel) {
        self.inner.set_lighting_model(model);
    }

    fn render(&mut self, view_state: &ViewState, light: &Light) {
        // Collect detailed gate diagnostics only for the first selection after a
        // scene change. The selector still runs once; normal frame selection avoids
        // the diagnostic counters and their per-depth storage.
        let collect_diagnostics = !self.reported_scene;
        let (visible_surfels, stats, cluster_count) =
            if let Some(runtime) = self.procedural_scene.as_mut() {
                select_procedural_scene(
                    runtime,
                    view_state,
                    self.viewport_width,
                    self.viewport_height,
                    self.selector.selection_config,
                    collect_diagnostics,
                )
            } else {
                self.selector.select(
                    view_state,
                    self.viewport_width,
                    self.viewport_height,
                    collect_diagnostics,
                )
            };

        if !self.reported_scene {
            println!(
                "ADAPTIVE CPU VISIBILITY: {} input -> {} rendered surfels; {} hierarchy nodes; {} collapsed clusters; {} culled clusters.",
                stats.input_surfels,
                stats.output_surfels,
                cluster_count,
                stats.collapsed_clusters,
                stats.culled_clusters,
            );
            let config = self.selector.selection_config;
            println!(
                "ADAPTIVE CPU GATES: proxy coverage error <= {:.2}px; normal-cone cosine >= {:.3}; depth span <= {:.3}; silhouette guard cosine = {:.3}.",
                config.maximum_proxy_coverage_error_pixels,
                config.minimum_normal_cosine,
                config.maximum_depth_span_world_units,
                config.silhouette_guard_cosine,
            );
            print_rejection_diagnostics(&stats);
            self.reported_scene = true;
        }

        self.inner.replace_surfels(visible_surfels);
        self.inner.render(view_state, light);
    }

    fn load_pixels(&mut self, new_pixels: Vec<Pixel>) {
        self.procedural_scene = None;
        self.append_surfels(new_pixels.into_iter().map(|pixel| RenderSurfel {
            position: SurfelVec3::new(pixel.x, pixel.y, pixel.z),
            normal: SurfelVec3::new(0.0, 0.0, 1.0),
            radius: pixel.size_factor.abs().max(1.0e-4) * 0.5,
            color: [pixel.r, pixel.g, pixel.b, pixel.a],
        }));
    }

    fn clear_scene(&mut self) {
        self.procedural_scene = None;
        self.source_surfels.clear();
        self.rebuild_selector();
        self.inner.clear_scene();
    }

    fn load_surfels(&mut self, new_surfels: Vec<RenderSurfel>) {
        self.procedural_scene = None;
        self.append_surfels(new_surfels);
    }

    fn load_procedural_scene(
        &mut self,
        scene: ProceduralScene,
        sampler_config: SamplerConfig,
        bounds: Aabb,
    ) {
        self.procedural_scene = None;
        self.source_surfels.clear();
        self.selector.set_source(&[]);

        let sampler = match AdaptiveSurfelSampler::new(sampler_config) {
            Ok(sampler) => sampler,
            Err(error) => {
                eprintln!(
                    "ADAPTIVE CPU VISIBILITY: invalid scene sampler ({error:?}); scene cannot be selected."
                );
                self.reported_scene = false;
                return;
            }
        };

        let fallback_surfels = resolve_material_surfels(
            scene
                .cached_surfels(&sampler, bounds)
                .unwrap_or_default()
                .into_iter()
                .map(|surfel| MaterialRenderSurfel {
                    position: SurfelVec3::new(
                        surfel.position.x,
                        surfel.position.y,
                        surfel.position.z,
                    ),
                    normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                    radius: surfel.radius,
                    material_id: MaterialId(surfel.material_id),
                }),
            demo_material_table(),
        );

        let mut runtime = ProceduralSceneRuntime {
            scene,
            sampler,
            bounds,
            build_config: self.selector.build_config,
            fallback_surfels,
        };

        // Prime the scene-owned hierarchy at load time. Subsequent unchanged-frame
        // lookups return the cached tree without flattening/copying source surfels.
        if let Err(error) = runtime.scene.cached_visibility_tree(
            &runtime.sampler,
            runtime.bounds,
            self.selector.build_config,
        ) {
            eprintln!(
                "ADAPTIVE CPU VISIBILITY: scene hierarchy build failed ({error:?}); using full-density input."
            );
        }

        self.procedural_scene = Some(runtime);
        self.reported_scene = false;
    }

    fn replace_surfels(&mut self, new_surfels: Vec<RenderSurfel>) {
        self.procedural_scene = None;
        self.source_surfels = new_surfels;
        self.rebuild_selector();
    }

    fn set_hud(&mut self, hud: HudState) {
        self.inner.set_hud(hud);
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.inner.resize(width, height);
        self.viewport_width = width;
        self.viewport_height = height;
    }

    fn diagnostics(&self) -> Option<RendererDiagnostics> {
        self.inner.diagnostics()
    }

    fn last_presentation_time_ms(&self) -> Option<f64> {
        self.inner.last_presentation_time_ms()
    }
}

fn select_procedural_scene(
    runtime: &mut ProceduralSceneRuntime,
    view_state: &ViewState,
    viewport_width: u32,
    viewport_height: u32,
    selection_config: SelectionConfig,
    collect_diagnostics: bool,
) -> (Vec<RenderSurfel>, VisibilityStats, usize) {
    let fallback_surfels = runtime.fallback_surfels.clone();
    let fallback = || {
        let count = fallback_surfels.len();
        (
            fallback_surfels.clone(),
            VisibilityStats {
                input_surfels: count,
                output_surfels: count,
                ..VisibilityStats::default()
            },
            0,
        )
    };

    let denominator = view_state.camera_z - view_state.ref_z;
    let projection_scale = view_state.scale / denominator;
    if !projection_scale.is_finite() || projection_scale == 0.0 {
        return fallback();
    }

    let view = VisibilityView::new(
        Vec3::new(view_state.angle_x, view_state.angle_y, view_state.angle_z),
        Vec3::new(
            -view_state.c_angle_x,
            -view_state.c_angle_y,
            -view_state.c_angle_z,
        ),
        Vec3::new(view_state.ref_x, view_state.ref_y, view_state.ref_z),
        Vec3::new(
            view_state.camera_x,
            view_state.camera_y,
            view_state.camera_z,
        ),
        view_state.z_offset,
        projection_scale,
        viewport_width,
        viewport_height,
    );

    let (selection, cluster_count) = {
        let tree = match runtime.scene.cached_visibility_tree(
            &runtime.sampler,
            runtime.bounds,
            runtime.build_config,
        ) {
            Ok(Some(tree)) => tree,
            Ok(None) | Err(_) => return fallback(),
        };
        let cluster_count = tree.cluster_count();
        let selection = if collect_diagnostics {
            tree.select_with_diagnostics(view, selection_config)
        } else {
            tree.select(view, selection_config)
        };
        let selection = match selection {
            Ok(selection) => selection,
            Err(_) => return fallback(),
        };
        (selection, cluster_count)
    };

    let selected = resolve_material_surfels(
        selection
            .surfels
            .into_iter()
            .map(|surfel| MaterialRenderSurfel {
                position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
                normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                radius: surfel.radius,
                material_id: MaterialId(surfel.material_id),
            }),
        demo_material_table(),
    );

    (selected, selection.stats, cluster_count)
}

struct AdaptiveSurfelSelector {
    tree: Option<SurfelClusterTree>,
    source_surfels: Vec<RenderSurfel>,
    material_colors: Vec<[f32; 4]>,
    build_config: ClusterBuildConfig,
    selection_config: SelectionConfig,
}

impl AdaptiveSurfelSelector {
    fn new() -> Self {
        Self {
            tree: None,
            source_surfels: Vec::new(),
            material_colors: Vec::new(),
            build_config: ClusterBuildConfig::default(),
            // The Field Demo looked splotchy at a 4 px maximum proxy-coverage gap.
            // Use a tighter 1 px live bound while validating image quality; benchmark
            // controls remain available for experiments without changing this default.
            selection_config: SelectionConfig {
                maximum_proxy_coverage_error_pixels: 1.0,
                minimum_normal_cosine: 0.975,
                maximum_depth_span_world_units: 301.0,
                ..SelectionConfig::default()
            },
        }
    }

    fn set_source(&mut self, surfels: &[RenderSurfel]) {
        self.source_surfels.clear();
        self.material_colors.clear();

        let mut material_ids = BTreeMap::<[u32; 4], u32>::new();
        let mut geometry_surfels = Vec::with_capacity(surfels.len());
        for surfel in surfels
            .iter()
            .copied()
            .filter(|surfel| render_surfel_is_valid(*surfel))
        {
            let color_key = surfel.color.map(f32::to_bits);
            let material_id = match material_ids.get(&color_key) {
                Some(id) => *id,
                None => {
                    let id = self.material_colors.len() as u32;
                    material_ids.insert(color_key, id);
                    self.material_colors.push(surfel.color);
                    id
                }
            };
            geometry_surfels.push(Surfel {
                position: Vec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
                normal: Vec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                radius: surfel.radius,
                material_id,
            });
            self.source_surfels.push(surfel);
        }

        self.tree = if geometry_surfels.is_empty() {
            None
        } else {
            match SurfelClusterTree::build(&geometry_surfels, self.build_config) {
                Ok(tree) => Some(tree),
                Err(error) => {
                    eprintln!(
                        "ADAPTIVE CPU VISIBILITY: hierarchy unavailable ({error:?}); rendering fixed-density input."
                    );
                    None
                }
            }
        };
    }

    fn cluster_count(&self) -> usize {
        self.tree
            .as_ref()
            .map_or(0, SurfelClusterTree::cluster_count)
    }

    fn select(
        &self,
        view_state: &ViewState,
        viewport_width: u32,
        viewport_height: u32,
        collect_diagnostics: bool,
    ) -> (Vec<RenderSurfel>, VisibilityStats, usize) {
        let input_count = self.source_surfels.len();
        let cluster_count = self.cluster_count();
        let fallback = || {
            let stats = VisibilityStats {
                input_surfels: input_count,
                output_surfels: input_count,
                ..VisibilityStats::default()
            };
            (self.source_surfels.clone(), stats, cluster_count)
        };

        let Some(tree) = self.tree.as_ref() else {
            return fallback();
        };

        let denominator = view_state.camera_z - view_state.ref_z;
        let projection_scale = view_state.scale / denominator;
        if !projection_scale.is_finite() || projection_scale == 0.0 {
            return fallback();
        }

        let view = VisibilityView::new(
            Vec3::new(view_state.angle_x, view_state.angle_y, view_state.angle_z),
            Vec3::new(
                -view_state.c_angle_x,
                -view_state.c_angle_y,
                -view_state.c_angle_z,
            ),
            Vec3::new(view_state.ref_x, view_state.ref_y, view_state.ref_z),
            Vec3::new(
                view_state.camera_x,
                view_state.camera_y,
                view_state.camera_z,
            ),
            view_state.z_offset,
            projection_scale,
            viewport_width,
            viewport_height,
        );

        let selection = if collect_diagnostics {
            tree.select_with_diagnostics(view, self.selection_config)
        } else {
            tree.select(view, self.selection_config)
        };
        let Ok(selection) = selection else {
            return fallback();
        };

        let mut selected = Vec::with_capacity(selection.surfels.len());
        for surfel in selection.surfels {
            let Some(color) = self
                .material_colors
                .get(surfel.material_id as usize)
                .copied()
            else {
                return fallback();
            };
            selected.push(RenderSurfel {
                position: SurfelVec3::new(surfel.position.x, surfel.position.y, surfel.position.z),
                normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                radius: surfel.radius,
                color,
            });
        }

        (selected, selection.stats, cluster_count)
    }
}

fn print_rejection_diagnostics(stats: &VisibilityStats) {
    for depth in &stats.rejections_by_depth {
        if depth.visited == 0 && depth.culled == 0 {
            continue;
        }
        if depth.visited == 0 {
            println!(
                "  depth {}: visited=0; culled={}.",
                depth.depth, depth.culled,
            );
            continue;
        }

        println!(
            "  depth {}: visited={}; accepted={}; culled={}; rejected[collapse-disabled={}, depth-span={}, too-few-sources={}, material={}, normal-cone={}, proxy-coverage-error={}, silhouette={}, invalid-normal={}]; max[proxy-coverage-error={:.2}px, depth-span={:.4}, normal-cone-cos={:.4}..{:.4}].",
            depth.depth,
            depth.visited,
            depth.accepted,
            depth.culled,
            depth.collapse_disabled,
            depth.depth_span,
            depth.too_few_sources,
            depth.material_mismatch,
            depth.normal_cone,
            depth.proxy_coverage_error,
            depth.silhouette,
            depth.invalid_representative_normal,
            depth.maximum_proxy_coverage_error_pixels,
            depth.maximum_depth_span_world_units,
            depth.minimum_normal_cone_cosine,
            depth.maximum_normal_cone_cosine,
        );
    }
}

fn render_surfel_is_valid(surfel: RenderSurfel) -> bool {
    let position_is_finite = surfel.position.x.is_finite()
        && surfel.position.y.is_finite()
        && surfel.position.z.is_finite();
    let normal_length_sq = surfel.normal.dot(surfel.normal);
    position_is_finite
        && surfel.normal.x.is_finite()
        && surfel.normal.y.is_finite()
        && surfel.normal.z.is_finite()
        && normal_length_sq.is_finite()
        && normal_length_sq > f32::EPSILON * f32::EPSILON
        && surfel.radius.is_finite()
        && surfel.radius > 0.0
        && surfel.color.iter().all(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::{AdaptiveSurfelSelector, ProceduralSceneRuntime, select_procedural_scene};
    use crate::{
        geometry::demo::material_color,
        graphics::surfel_renderer::{RenderSurfel, SurfelVec3},
        types::view_state::ViewState,
    };

    fn view_state() -> ViewState {
        ViewState {
            angle_x: 0.0,
            angle_y: 0.0,
            angle_z: 0.0,
            c_angle_x: 0.0,
            c_angle_y: 0.0,
            c_angle_z: 0.0,
            l_angle_x: 0.0,
            l_angle_y: 0.0,
            l_angle_z: 0.0,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_z: 10.0,
            ref_x: 0.0,
            ref_y: 0.0,
            ref_z: 0.0,
            z_offset: 1.0,
            scale: 10.0,
        }
    }

    fn plane(color: [f32; 4]) -> Vec<RenderSurfel> {
        (0..4)
            .flat_map(|y| {
                (0..4).map(move |x| RenderSurfel {
                    position: SurfelVec3::new(x as f32 * 0.01, y as f32 * 0.01, 0.0),
                    normal: SurfelVec3::new(0.0, 0.0, 1.0),
                    radius: 0.005,
                    color,
                })
            })
            .collect()
    }

    #[test]
    fn runtime_selector_collapses_a_uniform_front_facing_patch_to_source_representatives() {
        let source = plane([0.3, 0.6, 0.9, 1.0]);
        let mut selector = AdaptiveSurfelSelector::new();
        selector
            .selection_config
            .maximum_proxy_coverage_error_pixels = 100.0;
        selector.selection_config.maximum_depth_span_world_units = 100.0;
        selector.set_source(&source);

        let (selected, stats, nodes) = selector.select(&view_state(), 64, 64, false);
        assert_eq!(stats.input_surfels, 16);
        assert!(nodes > 0);
        assert_eq!(stats.collapsed_clusters, 1);
        assert!(!selected.is_empty());
        assert!(selected.len() < source.len());
        assert!(
            selected
                .iter()
                .all(|surfel| surfel.color == source[0].color)
        );
        assert!(selected.iter().all(|surfel| source.contains(surfel)));
    }

    #[test]
    fn runtime_default_keeps_larger_projected_patches_at_source_density() {
        let source = (0..4)
            .flat_map(|y| {
                (0..4).map(move |x| RenderSurfel {
                    // Four-pixel spacing makes this a genuinely broad patch: omitting
                    // a source sample must exceed the runtime's one-pixel coverage budget.
                    position: SurfelVec3::new(x as f32 * 4.0, y as f32 * 4.0, 0.0),
                    normal: SurfelVec3::new(0.0, 0.0, 1.0),
                    radius: 0.05,
                    color: [0.3, 0.6, 0.9, 1.0],
                })
            })
            .collect::<Vec<_>>();
        let mut selector = AdaptiveSurfelSelector::new();
        selector.set_source(&source);
        let (selected, stats, _) = selector.select(&view_state(), 64, 64, false);
        assert_eq!(stats.collapsed_clusters, 0);
        assert_eq!(selected, source);
    }

    #[test]
    fn procedural_runtime_consumes_the_scene_owned_visibility_cache() {
        use crate::geometry::{
            cache::ProceduralGeometry,
            implicit::{FieldProgram, Vec3},
            sampling::{Aabb, AdaptiveSurfelSampler, SamplerConfig},
            scene::{ProceduralScene, SceneTransform},
            visibility::{ClusterBuildConfig, SelectionConfig},
        };

        let field = FieldProgram::sphere(Vec3::ZERO, 0.42, 3).unwrap();
        let mut scene = ProceduralScene::with_objects([ProceduralGeometry::new(field)]);
        let sampler = AdaptiveSurfelSampler::new(SamplerConfig::for_error(0.12)).unwrap();
        let bounds = Aabb::new(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)).unwrap();
        scene.rebuild_surfels(&sampler, bounds).unwrap();

        let source = scene.cached_surfels(&sampler, bounds).unwrap();
        let source_count = source.len();
        let mut runtime = ProceduralSceneRuntime {
            scene,
            sampler,
            bounds,
            build_config: ClusterBuildConfig::default(),
            fallback_surfels: source
                .into_iter()
                .map(|surfel| RenderSurfel {
                    position: SurfelVec3::new(
                        surfel.position.x,
                        surfel.position.y,
                        surfel.position.z,
                    ),
                    normal: SurfelVec3::new(surfel.normal.x, surfel.normal.y, surfel.normal.z),
                    radius: surfel.radius,
                    color: material_color(surfel.material_id),
                })
                .collect(),
        };

        let mut fixed_density = SelectionConfig::default();
        fixed_density.maximum_proxy_coverage_error_pixels = 0.0001;
        let (selected, stats, nodes) =
            select_procedural_scene(&mut runtime, &view_state(), 64, 64, fixed_density, true);
        assert!(nodes > 0);
        assert!(
            !stats.rejections_by_depth.is_empty(),
            "diagnostic selection should report the visited hierarchy depths"
        );
        assert_eq!(stats.input_surfels, source_count);
        assert_eq!(selected.len(), stats.output_surfels);
        assert!(
            selected
                .iter()
                .all(|surfel| surfel.color == material_color(3))
        );

        // A transform-only update is reflected through the scene cache. Because
        // the adaptive octree is grid-aligned, translating the field can change its
        // emitted surfel count and therefore legitimately change the tree node count.
        runtime
            .scene
            .root_mut(0)
            .unwrap()
            .set_transform(SceneTransform::new(
                Vec3::new(0.05, 0.0, 0.0),
                Vec3::ZERO,
                1.0,
            ));
        runtime
            .scene
            .rebuild_surfels(&runtime.sampler, runtime.bounds)
            .unwrap();
        let moved_source_count = runtime
            .scene
            .cached_surfels(&runtime.sampler, runtime.bounds)
            .unwrap()
            .len();
        assert_ne!(moved_source_count, 0);
        let (moved, moved_stats, moved_nodes) =
            select_procedural_scene(&mut runtime, &view_state(), 64, 64, fixed_density, false);
        assert!(moved_nodes > 0);
        assert_eq!(moved_stats.input_surfels, moved_source_count);
        assert_eq!(moved.len(), moved_stats.output_surfels);
        if moved_source_count == source_count {
            assert_eq!(
                moved_nodes, nodes,
                "stable-count transform should retain the existing hierarchy topology"
            );
        }
        assert!(
            moved.iter().zip(selected.iter()).any(|(after, before)| {
                (after.position.x - before.position.x).abs() > 0.01
                    || (after.position.y - before.position.y).abs() > 0.01
                    || (after.position.z - before.position.z).abs() > 0.01
            }),
            "runtime selection must reflect the transformed scene, not the fallback snapshot",
        );
    }

    #[test]
    fn runtime_selector_does_not_merge_different_material_colors() {
        let mut source = plane([1.0, 0.0, 0.0, 1.0]);
        for surfel in source.iter_mut().skip(8) {
            surfel.color = [0.0, 0.0, 1.0, 1.0];
        }
        let mut selector = AdaptiveSurfelSelector::new();
        selector
            .selection_config
            .maximum_proxy_coverage_error_pixels = 100.0;
        selector.selection_config.maximum_depth_span_world_units = 100.0;
        selector.set_source(&source);

        let (selected, stats, _) = selector.select(&view_state(), 64, 64, false);
        assert_eq!(stats.collapsed_clusters, 0);
        assert_eq!(selected.len(), source.len());
        assert!(
            selected
                .iter()
                .any(|surfel| surfel.color[0] > surfel.color[2])
        );
        assert!(
            selected
                .iter()
                .any(|surfel| surfel.color[2] > surfel.color[0])
        );
    }

    #[test]
    fn invalid_projection_fails_open_to_fixed_density_input() {
        let source = plane([0.2, 0.4, 0.8, 1.0]);
        let mut selector = AdaptiveSurfelSelector::new();
        selector.set_source(&source);
        let mut view = view_state();
        view.camera_z = view.ref_z;
        let (selected, stats, _) = selector.select(&view, 64, 64, false);
        assert_eq!(selected, source);
        assert_eq!(stats.output_surfels, source.len());
    }
}
