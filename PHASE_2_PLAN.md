# Phase 2 — GPU correctness

> **Integration status — 2026-12-17:** Phase 2 implementation was integrated into `main` in squash commit [`aef541e`](https://github.com/archughes/perfectengine/commit/aef541ed544afaaa2424245c2670dff584c3fd1a). The latest user-reported tests pass (10 game tests, 20 benchmark tests) and the interactive app starts on the GTX 650/Vulkan. See [PHASE_2_VALIDATION.md](PHASE_2_VALIDATION.md) for the still-open qualification items: merged-HEAD all-target check, fresh CPU JSON/CSV smoke, the full GPU sample-count matrix, and visual/semantic comparison. The implementation is integrated; the GPU result is not declared fully qualified.

## Goal
Establish a trustworthy GPU execution path before performance tuning or new rendering representations. Preserve Phase 1 benchmark tooling and keep GPU results explicitly unqualified until validated on real hardware.

## Branch
`phase/02-gpu-correctness`, based on `phase/01-performance-harness`.

## Work sequence

1. **Dispatch/index correctness**
   - Use a one-dimensional workgroup layout for the one-dimensional pixel array.
   - Make dispatch count equal `ceil(batch_len / workgroup_size)`.
   - Guard every shader invocation against the runtime storage-array length.
   - Compute batch capacity from workgroup count, maximum storage-buffer binding size, and maximum buffer size.
   - Validate that the adapter supports the fixed 64-thread workgroup size.
2. **Deterministic GPU initialization**
   - Audit depth, depth-map, lock, and image buffer initialization.
   - Ensure every frame begins from defined values; add explicit clear passes where required.
3. **Batch and synchronization correctness**
   - Verify local pixel indices across batches and global framebuffer indices.
   - Audit queue submission ordering, storage hazards, atomics, and readback completion.
4. **GPU correctness fixtures**
   - Add tiny deterministic scenes with expected coverage, color, and depth outcomes.
   - Compare GPU output against a deliberately simple CPU reference with tolerances.
   - Include sample counts around workgroup and batch boundaries.
5. **Adapter/device diagnostics**
   - Record adapter identity, backend, driver, limits, enabled features, and whether timestamp queries are supported.
   - Keep adapter support separate from device-enabled timestamp features.
6. **Benchmark qualification**
   - Run GPU smoke tests and a modest matrix on real hardware.
   - Keep timing comparisons disabled or marked unqualified until image correctness passes.

## Initial implementation in this branch
- Replaced the accidental 8×8 dispatch for a linear pixel array with 64×1 workgroups.
- Added bounds checks using `arrayLength(&pixels)` in all three compute shaders.
- Dispatches now round up by workgroup size.
- Pixel batch capacity is constrained by workgroup count, storage binding size, and max buffer size.
- Framebuffer dimensions and per-buffer storage size are checked against adapter limits at construction and resize.
- Frame depth, ID, image, and lock buffers receive explicit clear commands before dispatch.
- Lock contention no longer reads depth state outside the atomic lock.
- Extracted CPU frame generation into deterministic, testable `render_cpu_frame` and added fixtures for empty output, source-index-aligned lighting transforms, and nearest-depth selection.
- Fixed a CPU renderer reference-path defect: its transformation array was prefilled to framebuffer size before appending samples, causing pixel indices to read unrelated zero entries.
- Fixed the lighting pass's out-of-bounds visibility flag, which was initialized true and could mark off-screen samples as shadowed.
- Added CPU-side unit tests for dispatch rounding, shader guard ordering, atomic-lock ordering, workgroup limits, batch limits, framebuffer limits, and diagnostics JSON escaping, and benchmark percentile/median calculations.
- Added a default diagnostics hook to the renderer trait; GPU benchmark JSON now records adapter identity, backend, driver, relevant device limits, enabled features, and timestamp-query adapter support.
- Updated benchmark status to `gpu_dispatch_corrected_unverified`.

## Known remaining risks
- This is not yet proof of GPU correctness. Buffer initialization, depth semantics, atomic behavior, batching, image packing, and readback still need explicit tests.
- GPU readback is retained by the renderer and the benchmark reports byte-level CPU/GPU comparison metrics. This is diagnostic, not a pass/fail correctness test.
- No GPU execution or Rust compilation has been performed by the remote agent; no local Vulkan adapter has been exercised from this environment.
- The CPU renderer still needs broader mathematical/reference tests before it can be treated as a pixel-perfect oracle. Projection, depth conventions, color channel order, and splat coverage remain to be validated.
- Explicit per-frame clears prioritize determinism over performance. Later profiling can evaluate resource reuse without weakening initialization guarantees.
- Existing rendering algorithms are intentionally unchanged.
- Do not merge Phase 2 until local compile, shader validation, GPU fixture comparisons, and benchmark smoke tests pass.

See [PHASE_2_VALIDATION.md](PHASE_2_VALIDATION.md) for the local command sequence.

## Exit gate
A reproducible test suite passes on at least one Vulkan adapter; tiny fixtures match the CPU reference within defined tolerances; batch-boundary tests pass; benchmark artifacts include adapter metadata; and no validation errors or out-of-bounds accesses are reported.
