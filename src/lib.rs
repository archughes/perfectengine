//! Shared PerfectEngine application, geometry, and renderer modules.
//!
//! Keeping these modules in the library target lets the application and
//! benchmark binaries use one compiled implementation without path-based
//! duplicate module trees or benchmark-only dead-code suppression.

pub mod events;
pub mod geometry;
pub mod graphics;
pub mod helpers;
pub mod renderer_mode;
pub mod types;
pub mod world;
