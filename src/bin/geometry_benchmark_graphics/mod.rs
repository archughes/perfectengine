// Reuse the production CPU projection and raster operations in the standalone
// geometry benchmark without importing the WGPU renderer or creating a window.
#[allow(dead_code)]
#[path = "../../graphics/operations.rs"]
pub mod operations;

#[allow(dead_code)]
#[path = "../../graphics/cpu_renderer.rs"]
pub mod cpu_renderer;
