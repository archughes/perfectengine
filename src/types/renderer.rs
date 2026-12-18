use crate::types::{light::Light, pixel::Pixel, view_state::ViewState};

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
