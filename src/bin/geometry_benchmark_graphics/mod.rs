// Reuse the production CPU projection and raster operations in the standalone
// geometry benchmark without importing the WGPU renderer or creating a window.
#[allow(dead_code)]
#[path = "../../graphics/hud.rs"]
pub mod hud;

#[allow(dead_code)]
#[path = "../../graphics/operations.rs"]
pub mod operations;

#[allow(dead_code)]
#[path = "../../graphics/cpu_renderer.rs"]
pub mod cpu_renderer;

// Reuse the production oriented-surfel CPU rasterizer for deterministic,
// off-screen qualification without constructing an SDL window.
#[allow(dead_code)]
#[path = "../../graphics/surfel_renderer.rs"]
pub mod surfel_renderer;

#[allow(dead_code)]
#[path = "../../graphics/gpu_surfel_renderer.rs"]
pub mod gpu_surfel_renderer;

#[allow(dead_code)]
#[path = "../../graphics/brdf.rs"]
pub mod brdf;
