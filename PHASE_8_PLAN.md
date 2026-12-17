# Phase 8 — Native WGPU Oriented-Surfel Renderer

**Status:** Target-adapter correctness qualification passed on NVIDIA GeForce GTX 650 (Vulkan); interactive application smoke test pending  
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

Phase 8 must not describe thresholds as statistically frozen. Its CPU/GPU parity report records the measured error distributions; numerical acceptance limits remain provisional because only one target run is available and the PNG collection has not been independently reviewed. No GPU speedup is claimed by this correctness phase.

## Phase 8 target-adapter qualification result

**Run commit:** `72ee79956034cfb46df498240424e05cc40a7787`  
**Platform:** Windows 10 x64  
**Adapter:** NVIDIA GeForce GTX 650, Vulkan backend, NVIDIA driver  
**Fixtures:** 4/4 captured; 32/32 view/light comparisons completed.

| Fixture | Surfels | Minimum IoU | Minimum CPU recall | Maximum byte error | Maximum contour p95 (px) | CPU p95 mean (ms) | GPU p95 mean incl. readback (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|
| Capsule | 2,058 | 1.00000 | 1.00000 | 1 | 0.00 | 4.099 | 3.199 |
| Composite | 5,919 | 1.00000 | 1.00000 | 14 | 0.00 | 6.329 | 2.974 |
| Rounded box | 6,690 | 1.00000 | 1.00000 | 1 | 0.00 | 6.109 | 2.739 |
| Sphere | 5,958 | 1.00000 | 1.00000 | 0 | 0.00 | 6.100 | 2.857 |

Across all 32 cases, IoU, CPU recall, and GPU precision were 1.00000; contour p95 was 0.00 px. Maximum mean byte error was 0.000, and maximum overlapping-pixel shading error was 0.001. Maximum per-pixel byte error was 14 (composite fixture).

The 350,000-surfel lifecycle check passed with six GPU batches, deterministic repeated frames, transparent empty-scene output, 16,384 visible pixels, and successful resize to 640x480.

Timing is diagnostic only: GPU wall time includes compute submission and blocking readback; it is not a device execution timestamp and excludes SDL upload/presentation. CPU time is off-screen and excludes presentation. The observed timings do not establish a performance win. One target run and no independent PNG review mean run-to-run variance and visual sign-off remain open.

## Source acceptance

- [x] Native scene data reaches WGPU as oriented surfel records, without Pixel conversion.
- [x] GPU record alignment and field offsets are tested.
- [x] Transform, oriented coverage, depth, deterministic tie resolution, color, and normal lighting stages are implemented.
- [x] Subpixel, edge-on, clipping, and equal-depth cases are represented in the shader pipeline.
- [x] Adapter storage, buffer, texture, workgroup, dispatch, and batch limits are checked.
- [x] CPU/GPU fixture comparison and 350k/lifecycle qualification runner are implemented.
- [x] CPU reference and legacy WGPU Pixel paths remain available; the default is unchanged.
- [x] Explicit `gpu-surfel-demo` application mode is implemented.

## Target execution status

- [x] Windows `cargo test --all-targets` and release builds pass with WESL compilation.
- [x] All four CPU/GPU fixture comparisons complete on the NVIDIA GeForce GTX 650 (Vulkan).
- [x] All 32 views meet the runner's provisional parity checks: IoU/recall/precision 1.0 and contour p95 0.00 px.
- [x] Empty-scene, 350k multi-batch, deterministic repeat, and resize smoke checks pass; six batches were used.
- [x] Target adapter and backend/driver identity are recorded.
- [ ] `gpu-surfel-demo gpu-info` interactive application smoke test passes.
- [ ] A second target run and PNG visual review are collected (evidence strengthening, not a blocker for the automated correctness run).
- [ ] Test a newer adapter when one is available (optional cross-adapter coverage).

## Out of scope

- Performance tuning beyond correctness-driven fixes.
- Rewriting the legacy Pixel renderer.
- Removing the CPU reference renderer.
- Changing the default renderer or automatically promoting native WGPU surfels.

## Exit deliverable

A selectable native WGPU oriented-surfel renderer, with target-adapter correctness results against the CPU reference and the Phase 7 fixture set. Phase 9 owns optimization and any measured performance claims.
