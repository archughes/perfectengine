# Phase 9 — Quality and Performance Optimization

**Status:** Planned  
**Dependency:** Phase 8 native WGPU renderer; Phase 7 frozen baselines  
**Suggested branch:** `phase/09-surfel-optimization`

## Goal

Improve the native WGPU surfel path only where profiling identifies a bottleneck. Preserve the Phase 7 correctness and image-quality thresholds throughout optimization.

## Benchmark matrix

Run the same fixed scenes and configurations used in Phase 7:

- Scene classes: low overlap, high overlap, analytic implicit field, and teapot.
- Sample counts: representative small, medium, and high loads, including the actual application scene and the configured 350,000-surfel ceiling.
- Resolutions: 640x480, 1280x720, and 1920x1080 where supported.
- Renderers: legacy WGPU Pixel, CPU oriented-surfel reference, and native WGPU oriented-surfel.
- Builds: release only for performance comparisons.

Use a fixed warm-up and measurement window (initial default: 30 warm-up frames and 120 measured frames). Repeat runs and report run-to-run variation.

## Measurements

Report separately:

- Geometry/surfel generation and startup time.
- CPU preparation and per-frame submission time.
- GPU stage time when timestamp queries are supported.
- End-to-end frame time and presentation time.
- p50, p95, mean, and maximum frame time.
- Surfel throughput, upload bytes, buffer sizes, and estimated resident memory.

Record adapter, driver, API backend, resolution, commit SHA, and relevant feature/limit information. Do not combine CPU wall time and GPU timestamp time into one ambiguous number.

## Optimization order

Use profiles to choose work, not intuition. Candidate areas include:

1. Surfel transform and frame preparation.
2. Projected footprint bounds and coverage dispatch.
3. Depth contention and deterministic resolve.
4. Buffer upload, staging, and readback/presentation.
5. Overdraw and high-overlap scenes.
6. Persistent allocation and resize behavior.

For each optimization, retain a before/after benchmark result and verify the Phase 7 image metrics. Do not weaken correctness tolerances to make a benchmark pass.

## Performance decision gates

A performance-improvement claim requires a same-hardware, same-resolution, same-scene, same-sample-count comparison against the legacy WGPU Pixel path.

The promotion target is:

- At least 10% lower p95 end-to-end frame time on the predeclared high-load workload, at equivalent or better Phase 7 image-quality results.
- No more than 5% p95 regression on the other predeclared representative workloads.
- No memory or adapter-limit regression that breaks the target GTX 650 configuration.

If the target hardware cannot satisfy those gates, report the result honestly. A path may still be retained as a capability/quality option, but it must not be described as a performance improvement or promoted on performance grounds.

## Acceptance criteria

- [ ] Every optimization has a profile-backed reason and before/after results.
- [ ] All Phase 7 correctness and quality thresholds continue to pass.
- [ ] The full benchmark matrix is repeatable.
- [ ] p95 improvement and regression gates are evaluated on the target hardware.
- [ ] Startup, CPU submission, GPU execution, and presentation costs are reported separately.
- [ ] Memory and device-limit behavior remain within budget.
- [ ] The conclusion distinguishes faster, visually better, capability-only, and inconclusive outcomes.

## Out of scope

- New rendering features not required by the qualification suite.
- Changing the renderer default.
- Removing either reference implementation.
- Rapier, collider work, or procedural systems.

## Exit deliverable

A benchmark report with raw results, reproducible commands, profile-backed changes, and a recommendation for Phase 10. The recommendation may be "do not promote."
