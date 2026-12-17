# Phase 8 — Native WGPU Oriented-Surfel Renderer

**Status:** Implementation and local qualification harness committed; target-adapter execution pending  
**Dependency:** Phase 7 first-run qualification baseline  
**Branch:** `phase/08-wgpu-surfel-renderer`

## Goal

Implement an opt-in native WGPU oriented-surfel renderer. It consumes the sampled surfel representation directly; the native scene path does not convert through legacy `Pixel` records.

The CPU `SurfelRenderer` remains the image reference. The existing WGPU Pixel renderer remains the legacy baseline and fallback. The default application renderer is unchanged.

## Implemented in source

### GPU data model

- `GpuSurfel` is an explicit 80-byte, 16-byte-aligned storage record: position/radius, normal, radius-scaled tangent, radius-scaled bitangent, and color.
- Layout tests assert field offsets, alignment, total stride, and uniform parameter layouts.
- Static surfel buffers are uploaded once per geometry revision. Per-frame changes update the shared view/light uniform buffer.
- Invalid/non-finite positions, radii, normals, and colors are rejected during preparation.

### Compute pipeline

The native renderer has independent WESL stages for:

1. Framebuffer clear.
2. Surfel object/camera transform and tangent-frame projection.
3. Oriented ellipse/line footprint depth accumulation.
4. Stable ownership selection.
5. Color and normal-based lighting resolve.

Coverage handles subpixel points, ellipse support, edge-on line support, and framebuffer clipping. Depth uses an order-preserving float key; exact equal-depth overlaps select the lowest global surfel index in a separate pass. Signed zero is canonicalized to match the CPU renderer's equality behavior. Color writes happen only after deterministic ownership is resolved.

Large geometry is split into adapter-safe batches. Framebuffer storage, workgroup, and clear-dispatch limits are checked before allocation. Empty input, invalid surfels, resize, and reuse of frame allocations are covered by source tests and the capacity smoke runner. Timestamp-query support is reported but not required.

### Application paths

The following routes are separate and remain selectable:

- `surfel-demo`: CPU oriented-surfel reference.
- `gpu surfel-demo`: legacy WGPU Pixel adapter.
- `gpu-surfel-demo`: native WGPU oriented-surfel pipeline.
- `gpu`: unchanged legacy default application.

The native application scene builds `RenderSurfel` values from the sampler and passes them directly to the GPU renderer.

## Qualification harness

Run from Windows PowerShell at the repository root:

```powershell
git switch phase/08-wgpu-surfel-renderer
git pull --ff-only
.\scripts\qualify-phase8.ps1
```

The runner performs `cargo test --all-targets`, builds the application and geometry benchmark in release mode, then compares native WGPU output with the CPU oriented-surfel renderer for the four Phase 7 analytic fixtures. Each fixture uses the same geometry, four orientations, two light positions, 512x512 output, two warmups, and ten measured frames. It records IoU, recall/precision, byte and overlapping-shading errors, contour distance, CPU timing, GPU timing, adapter and driver metadata, and PNG captures.

A separate lifecycle check covers an empty scene, 350,000 surfels (the renderer's 65,536-record dispatch cap guarantees multiple batches), deterministic repeated frames, and resize to 640x480. It asserts that more than one batch was actually built and records the count. Unit tests check resource limits and data layouts. Outputs are summarized under `results/phase8/REPORT.md`; all raw JSON and images remain local under the ignored `results/phase8/quality` directory.

The GPU frame timing includes compute submission and blocking buffer readback. It is host wall time, not a GPU execution timestamp, and excludes SDL presentation. The CPU timing is off-screen and also excludes presentation. These numbers are for diagnosis only; Phase 9 owns performance optimization.

## Phase 7 baseline and tolerances

Phase 7's first target-Windows run passed its test/build workflow and completed its four fixture captures, teapot parity capture, and 24-record legacy CPU/WGPU matrix without configuration errors. The user elected not to repeat the run or upload the PNG collection. Therefore the first-run metrics are the available baseline, but run-to-run variance, visual review, and GTX 650 adapter identity were not independently verified.

Phase 8 must not describe thresholds as statistically frozen. Its CPU/GPU parity report records the measured error distributions; numerical acceptance limits will be finalized from the target-adapter results. No GPU speedup is claimed by this correctness phase.

## Source acceptance

- [x] Native scene data reaches WGPU as oriented surfel records, without Pixel conversion.
- [x] GPU record alignment and field offsets are tested.
- [x] Transform, oriented coverage, depth, deterministic tie resolution, color, and normal lighting stages are implemented.
- [x] Subpixel, edge-on, clipping, and equal-depth cases are represented in the shader pipeline.
- [x] Adapter storage, buffer, texture, workgroup, dispatch, and batch limits are checked.
- [x] CPU/GPU fixture comparison and 350k/lifecycle qualification runner are implemented.
- [x] CPU reference and legacy WGPU Pixel paths remain available; the default is unchanged.
- [x] Explicit `gpu-surfel-demo` application mode is implemented.

## Target execution still required

- [ ] Windows `cargo test --all-targets` and release builds pass with WESL compilation.
- [ ] All four CPU/GPU fixture comparisons complete on the target adapter.
- [ ] GPU output meets the numerical and visual tolerances selected from the observed parity data.
- [ ] Empty, 350k multi-batch, deterministic repeat, and resize smoke checks pass on the target adapter.
- [ ] `gpu-surfel-demo gpu-info` interactive application smoke test passes.
- [ ] Adapter and driver identity are recorded; test a newer adapter too when one is available.

## Out of scope

- Performance tuning beyond correctness-driven fixes.
- Rewriting the legacy Pixel renderer.
- Removing the CPU reference renderer.
- Changing the default renderer or automatically promoting native WGPU surfels.

## Exit deliverable

A selectable native WGPU oriented-surfel renderer, with target-adapter correctness results against the CPU reference and the Phase 7 fixture set. Phase 9 owns optimization and any measured performance claims.
