A non-polygon-based graphics engine written in Rust using SDL2 and WGPU.

After setting up your Rust environment, pull the code and run:

    cargo run --release

Command-line arguments:

- gpu: existing WGPU Pixel renderer (default outside surfel-demo mode)
- cpu: existing CPU Pixel renderer
- surfel-demo: generate a composite implicit-field scene and adaptively sample it
- gpu-info: print GPU adapter and device limits
- fullscreen: run fullscreen
- framerate: print frame timing
- w=[width]: set window width
- h=[height]: set window height

Arguments can be combined, for example:

    cargo run --release -- gpu surfel-demo

## Phase 6 field-generated surfel application path

The application keeps the original Pixel/Gmsh scene as its default. The new field-generated scene is opt-in:

    cargo run --release -- surfel-demo

This opens the direct CPU oriented-surfel reference renderer. It rasterizes each surfel as a projected disk/ellipse, uses its normal for diffuse lighting, and preserves the surfel radius and material color.

To compare the same generated geometry through the existing WGPU path:

    cargo run --release -- gpu surfel-demo gpu-info framerate

That comparison converts the samples through the Phase 3 calibrated Pixel adapter. It therefore uses the existing screen-aligned square-splat renderer and does not consume surfel normals. The two paths are deliberately identified separately rather than presented as equivalent implementations.

The legacy application remains the default:

    cargo run --release -- gpu

The main demo uses implicit sphere, rounded-box, capsule, union, and difference field operations. The sampler is bounded by a 350,000-surfel budget and a 2,000,000-cell budget. Its startup summary reports emitted surfels, visited cells, maximum retained cell diagonal, and maximum surface residual.

## GPU shader language

GPU shader sources are authored as WESL (.wesl) under src/graphics/. WESL is a WGSL-compatible extension that adds shader-module imports and conditional translation. The build script links each entry shader into WGSL during Cargo build; wgpu receives the generated WGSL through include_wesl!.

- Edit the .wesl source files, not generated artifacts.
- WESL compilation runs automatically through build.rs during cargo check / cargo build.
- The current migration preserves shader logic; shared shader modules and conditional variants can be introduced in follow-up work.
- WESL reference: https://wesl-lang.dev/

## Incremental builds and cleanup

Cargo incremental compilation is enabled for development and optimized release builds. The release profile keeps incremental compiler state under target/, which can make repeated optimized builds faster after source changes, at the cost of additional disk space.

WESL's build script registers the source modules used by each shader with Cargo. When those shader inputs are unchanged, Cargo skips the WESL build script and reuses the generated shader artifacts.

On Windows PowerShell, inspect and optionally remove this repository's generated build artifacts:

    .\scripts\clean.ps1 -DryRun
    .\scripts\clean.ps1

The script reports the size of target/ and asks before deleting it. Use .\scripts\clean.ps1 -Force to skip the prompt. Cleaning removes compiled binaries, dependency build outputs, generated WESL artifacts, and incremental compiler caches for this repository. It does not delete source files, Cargo.lock, or the global Cargo download cache.
