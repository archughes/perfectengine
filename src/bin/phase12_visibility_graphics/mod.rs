// Reuse the production CPU oriented-surfel rasterizer for off-screen
// Phase 12 image comparisons without constructing an SDL window.
#[allow(dead_code)]
#[path = "../../graphics/hud.rs"]
pub mod hud;

#[allow(dead_code)]
#[path = "../../graphics/operations.rs"]
pub mod operations;

#[allow(dead_code)]
#[path = "../../graphics/surfel_renderer.rs"]
pub mod surfel_renderer;

#[allow(dead_code)]
#[path = "../../graphics/brdf.rs"]
pub mod brdf;
