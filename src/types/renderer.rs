use crate::{
    geometry::{
        sampling::{Aabb, SamplerConfig},
        scene::ProceduralScene,
    },
    graphics::surfel_renderer::{MaterialRenderSurfel, RenderSurfel, resolve_material_surfels},
    types::{
        hud::HudState,
        light::{Light, LightingModel},
        material::MaterialTable,
        pixel::Pixel,
        view_state::ViewState,
    },
};

/// Keep the legacy square-splat conversion independent from the geometry module
/// so standalone renderer benchmark binaries can reuse this trait unchanged.
const LEGACY_SURFEL_FOOTPRINT_SCALE: f32 = 0.65;

#[derive(Clone, Debug)]
pub struct RendererDiagnostics {
    pub adapter_name: String,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub max_texture_dimension_2d: u32,
    pub max_storage_buffer_binding_size: u32,
    pub max_buffer_size: u64,
    pub max_compute_workgroups_per_dimension: u32,
    pub max_compute_workgroup_size_x: u32,
    pub max_compute_invocations_per_workgroup: u32,
    pub enabled_features: String,
    pub adapter_supports_timestamp_queries: bool,
}

pub trait Renderer<'a> {
    fn render(&mut self, view_state: &ViewState, light: &Light);
    fn load_pixels(&mut self, new_pixels: Vec<Pixel>);

    /// Selects shading for renderers that support the experimental material BRDF.
    /// Legacy renderers ignore this setting.
    fn set_lighting_model(&mut self, _model: LightingModel) {}

    /// Removes all geometry from the current interactive scene.
    fn clear_scene(&mut self) {}

    /// Appends oriented surfels. Pixel renderers receive a calibrated compatibility adapter.
    fn load_surfels(&mut self, surfels: Vec<RenderSurfel>) {
        let pixels = surfels
            .into_iter()
            .map(|surfel| Pixel {
                id: 1,
                x: surfel.position.x,
                y: surfel.position.y,
                z: surfel.position.z,
                r: surfel.color[0],
                g: surfel.color[1],
                b: surfel.color[2],
                a: surfel.color[3],
                size_factor: surfel.radius * 2.0 * LEGACY_SURFEL_FOOTPRINT_SCALE,
            })
            .collect();
        self.load_pixels(pixels);
    }

    /// Loads stable-ID surfels with their shared material table. Renderers
    /// without a native material path receive the compatibility RGBA conversion.
    fn load_material_surfels(
        &mut self,
        surfels: Vec<MaterialRenderSurfel>,
        materials: MaterialTable,
    ) {
        self.load_surfels(resolve_material_surfels(surfels, &materials));
    }

    /// Supplies a sampled procedural scene and its cache inputs. The experimental
    /// adaptive renderer can consume the scene-owned visibility hierarchy directly.
    fn load_procedural_scene(
        &mut self,
        _scene: ProceduralScene,
        _sampler_config: SamplerConfig,
        _bounds: Aabb,
    ) {
    }

    /// Replaces the active oriented-surfel set. Renderers may override this to
    /// avoid the clear-and-append path when geometry changes every frame.
    fn replace_surfels(&mut self, surfels: Vec<RenderSurfel>) {
        self.clear_scene();
        self.load_surfels(surfels);
    }

    /// Replaces the HUD snapshot used during the next frame presentation.
    fn set_hud(&mut self, _hud: HudState) {}
    // The interactive app calls resize; the standalone benchmark has no window event loop.
    #[allow(dead_code)]
    fn resize(&mut self, width: u32, height: u32);

    // Optional readback is consumed by the benchmark binary, not the interactive app.
    #[allow(dead_code)]
    fn readback_rgba(&self) -> Option<&[u8]> {
        None
    }

    fn diagnostics(&self) -> Option<RendererDiagnostics> {
        None
    }

    // Time spent uploading the output texture and presenting the SDL canvas
    // during the most recent render call. Compute/raster work is excluded.
    #[allow(dead_code)]
    fn last_presentation_time_ms(&self) -> Option<f64> {
        None
    }
}
