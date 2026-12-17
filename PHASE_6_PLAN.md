# Phase 6 — Renderer Integration and Optimization

## Scope

Phases 4 (Rapier/collider integration) and 5 (procedural systems) are intentionally skipped. Phase 6 is the only remaining development phase.

The objective is to move the Phase 3 implicit-field and adaptive-surfel architecture into the interactive application, compare it with the existing Pixel/WESL renderer, then optimize only measured bottlenecks.

## Current integration checkpoint

- The application has an opt-in surfel-demo mode that builds a composite scene from sphere, rounded-box, capsule, union, and difference fields.
- The scene is adaptively sampled once at startup with bounded cell and surfel budgets.
- SurfelRenderer is a direct CPU reference renderer. It projects each surfel tangent frame into a screen-space ellipse, uses depth testing, preserves material color, and applies diffuse lighting from the surfel normal.
- The same geometry can be sent through the existing WGPU Pixel renderer using the calibrated Phase 3 compatibility adapter. That adapter deliberately drops normals and retains the old square-splat behavior.
- The default application and its legacy Pixel/Gmsh scene remain unchanged.
- No claim is made that the current WGPU path is an oriented-surfel renderer.

## Validation status

The application integration is committed on the Phase 6 branch, but a Rust build and interactive SDL run have not yet been executed in this hosted environment. Treat runtime behavior and measured performance as unverified until the consolidated local smoke-test batch below passes.

## Local smoke tests

Run from a clean checkout:

    cargo check --all-targets
    cargo test --bin perfectengine
    cargo test --bin perfectengine-benchmark
    cargo test --bin geometry-benchmark

Launch both field-generated application paths:

    cargo run --release -- surfel-demo
    cargo run --release -- gpu surfel-demo gpu-info framerate

Also launch the unchanged legacy app:

    cargo run --release -- gpu

Check the following:

- The direct CPU surfel path opens and displays all three material groups and the cutout, with no missing geometry or persistent artifacts.
- Dragging the left mouse button rotates the scene; camera and light controls still function.
- Resizing the window preserves the expected projection and updates the texture dimensions.
- The WGPU compatibility path produces the same sampled geometry with the expected legacy square-splat appearance.
- The legacy default path still loads the cube and Gmsh asset.
- Record startup sampling time, emitted surfel count, CPU frame time, and GPU compatibility frame time.

## Remaining Phase 6 work

1. Validate the new direct renderer and app path on the user's Windows/GTX 650 environment.
2. Compare direct oriented surfels against the compatibility renderer and legacy app, including silhouette, orientation, and frame-time behavior.
3. Implement a native WGPU oriented-surfel path only after the CPU reference is visually qualified.
4. Profile and optimize sampling, rasterization, upload, and dispatch based on the measured comparison.
5. Decide whether the new path should become the default; retain a selectable legacy fallback until that decision is supported by visual and performance evidence.

## Constraints

- Do not add Rapier or collider work.
- Do not open a separate procedural-systems phase.
- Do not remove the legacy renderer before the new path is qualified.
- Keep correctness and visual comparisons separate from performance measurements.
