# Phase 8 — Native WGPU Oriented-Surfel Renderer

**Status:** Planned  
**Dependency:** Phase 7 qualification suite and frozen acceptance thresholds  
**Suggested branch:** `phase/08-wgpu-surfel-renderer`

## Goal

Implement a true WGPU oriented-surfel renderer. It must consume surfel data directly; converting surfels to legacy `Pixel` records is not a native implementation.

The CPU `SurfelRenderer` remains the reference implementation. The existing WGPU Pixel renderer remains the legacy baseline and fallback.

## Work

### 1. GPU data model

Define a documented, alignment-safe GPU surfel representation containing the data required by the renderer:

- Object-space position.
- Surface normal and tangent-frame information (or enough information to construct a stable frame).
- Support radius / footprint.
- Material or color data.
- Any explicit validity or stable tie-break identifier required by the pipeline.

Add CPU-side layout tests for field offsets, alignment, and total stride. Avoid implicit assumptions about Rust struct layout matching WGSL/WESL storage layout.

Upload static geometry once and update only camera, object, and light state per frame unless the geometry itself changes.

### 2. Native compute pipeline

Build a WGPU path with separate, testable stages for:

- Transforming surfel centers and orientation data.
- Projecting oriented tangent frames into screen-space footprints.
- Rasterizing ellipse/disk coverage with bounded pixel work.
- Resolving depth and color deterministically.
- Applying material color and normal-based lighting.
- Producing the output texture consumed by the SDL application.

The implementation must handle subpixel footprints, grazing/edge-on surfels, clipping, overlapping samples, resize, and empty/invalid input. Define deterministic depth tie-breaking; do not rely on nondeterministic atomics to choose color for equal-depth samples.

The exact dispatch strategy is an implementation choice, but avoid a design that serially loops through every surfel for every output pixel unless Phase 7 measurements justify it.

### 3. Resource and adapter behavior

- Validate storage-buffer, workgroup, texture, and dispatch limits before allocation/dispatch.
- Batch large surfel sets when required by adapter limits.
- Keep allocations persistent across frames where dimensions and capacities are unchanged.
- Support adapters without timestamp-query support; report that stage timing is unavailable rather than fabricating it.
- Preserve a working CPU reference and legacy WGPU renderer.

### 4. Application access

Add an explicit opt-in launch mode for the native WGPU surfel path (provisionally `gpu-surfel-demo`). Keep these paths distinct:

- `surfel-demo`: CPU oriented-surfel reference.
- `gpu surfel-demo`: legacy WGPU Pixel compatibility path.
- `gpu-surfel-demo`: native WGPU oriented-surfel path.
- `gpu`: unchanged legacy default application.

The exact argument spelling may be adjusted to fit the existing parser, but the three renderer paths must remain unambiguous.

## Validation

- Unit-test GPU data layout, projection math, footprint bounds, clipping, and depth tie-breaking.
- Compare deterministic GPU output against CPU reference output for the Phase 7 fixture matrix, using the frozen tolerances.
- Validate normal response under changing light directions and object/camera rotations.
- Validate empty scene, max-budget scene, resize, repeated frames, and device-limit rejection.
- Run on the target GTX 650 setup and at least one newer WGPU adapter if available.
- Record adapter and driver information with every GPU validation result.

## Acceptance criteria

- [ ] No conversion through legacy `Pixel` structures in the native surfel path.
- [ ] GPU data layout is explicitly tested.
- [ ] Oriented footprint, depth, color, and normal lighting work on the GPU.
- [ ] CPU/GPU output stays within Phase 7 frozen tolerances.
- [ ] Device limits and large-buffer batching are handled safely.
- [ ] Legacy GPU and CPU paths remain available.
- [ ] Native GPU path passes the application smoke tests on the target adapter.
- [ ] No default-renderer change occurs in this phase.

## Out of scope

- Performance tuning beyond correctness-driven fixes.
- Rewriting the legacy GPU renderer.
- Removing the CPU reference renderer.
- Automatically promoting the new renderer to default.

## Exit deliverable

A selectable native WGPU oriented-surfel renderer with correctness results against the CPU reference and Phase 7 fixtures. It may be slower than the legacy GPU renderer at this point; Phase 9 owns optimization and measured performance claims.
