# Phase 9 — Quality and Performance Optimization

**Status:** Target Windows numerical qualification and predeclared performance gate passed on NVIDIA GeForce GTX 650 (Vulkan); manual PNG visual review remains pending  
**Dependency:** Phase 8 native WGPU oriented-surfel renderer  
**Branch:** `phase/09-surfel-optimization`  
**Base:** `phase/08-wgpu-surfel-renderer`

## Goal

Optimize the native WGPU surfel path only where same-machine measurements identify a worthwhile cost. Keep the Phase 8 CPU/GPU parity checks intact. The native path remains opt-in; Phase 9 does not change the application default.

## Profile-backed candidate change

The Phase 8 command encoder opened one compute pass per surfel batch for each of the transform, depth, ownership, and resolve stages. On the GTX 650 Phase 8 capacity run, 350,000 surfels used six batches.

Phase 9 adds a grouped-dispatch mode that records all batches for a given stage in one compute pass. The clear, transform, depth, owner, and resolve stages remain separate and retain their original dispatch and bind-group sequence. The Phase 8 per-batch-pass command stream remains available through an internal benchmark constructor.

The 350,000-surfel A/B runs both command streams on one adapter with identical inputs, shaders, framebuffer size, batch partition, warmups, and measured frame count. It asserts byte-identical output and repeats the resize/visible-output checks. This isolates pass-boundary/command-encoding overhead without weakening the depth or ownership algorithms. It is a candidate optimization only; no benefit is claimed until the target run demonstrates it.

## Instrumentation and measurements

When the adapter advertises `TIMESTAMP_QUERY`, the profiled native renderer records hardware timestamps around five stages: clear, transform, depth, owner, and shade/resolve. Timestamp profiling is opt-in and is not enabled in the normal application renderer. Unsupported adapters report stage timing as unavailable rather than substituting host timing.

The hidden-window benchmark worker can run three modes with the same deterministic generated Pixel records, camera, light, dimensions, hidden SDL window, texture upload, and canvas presentation calls:

- `cpu`: legacy CPU Pixel renderer.
- `gpu`: legacy WGPU Pixel renderer.
- `gpu-surfel`: native WGPU oriented-surfel renderer, prepared from the same input positions and colors.

For each renderer/run, the worker separates initialization, geometry generation, renderer load/preparation, total render call time, renderer work (total less measured SDL upload/presentation calls), and SDL presentation-call time. It saves per-frame CSV and frame summary JSON. Native off-screen hardware stage timestamps are recorded separately by `geometry-benchmark`; do not combine stage time and host wall time into one metric.

Memory output is a source-layout estimate, not driver resident-memory telemetry. The worker also estimates static native geometry upload at load and per-frame input upload: the legacy Pixel path performs three full Pixel-batch writes per frame, while native surfels keep geometry resident and update the 23-f32 frame uniform. These byte counts are derived from the current source command stream. Adapter identity, backend, driver, limits, enabled features, commit SHA, resolution, workload, and build profile are retained.

## Qualification matrix

Run the full Windows PowerShell suite in release mode:

- Analytic sampler fixtures: sphere, rounded box, capsule, and composite at 640x480, 1280x720, and 1920x1080.
- CPU/GPU native oriented-surfel parity: the Phase 8 eight view/light combinations per fixture, with GPU timestamps when supported.
- High-overlap duplicate-sample stress: composite samples repeated 8x at 640x480 and 1280x720.
- Actual MSH teapot: CPU oriented-surfel reference versus native WGPU, including preparation, device initialization, geometry upload, stage timing, and PNG differences.
- 350,000-surfel per-batch versus grouped-pass A/B: 30 warmup frames and 120 measured frames by default; exact output equality and resize checks remain mandatory.
- Same-input hidden-window matrix: CPU Pixel, legacy WGPU Pixel, and native WGPU surfel; 10k, 100k, and 350k samples; synthetic sphere and high-overlap scenes; 640x480 and 1280x720; two complete repeat runs by default.
- Optional 1920x1080 window matrix for both GPU renderers at 100k and 350k samples.

The runner executes `cargo test --all-targets`, builds all three required release binaries, writes environment metadata, saves per-frame CSV and JSON, and produces `results/phase9/REPORT.md`. Raw captures are local-only under `results/phase9`.

## Predeclared performance gate

A performance improvement is only established by the same-hardware hidden-window comparison with equivalent input generation, camera, light, resolution, scene, sample count, warmup, and measurement windows.

- Primary gate: at least 10% lower native-WGPU p95 total render-call time than legacy WGPU Pixel on `high-overlap`, 350,000 samples, 1280x720, across at least two paired runs.
- Regression gate: no other core paired configuration may show more than 5% worse native-WGPU p95 total render-call time than legacy WGPU Pixel.
- Core matrix completeness: two paired runs for every combination of two scenes, three sample counts, and two resolutions (12 configurations).
- Correctness gate: Phase 8 native GPU vs CPU oriented-surfel parity must continue to complete across the four analytic fixtures and all eight views per fixture; compare mask/contour/byte/shading metrics, do not loosen existing tolerances.
- Device gate: no regression that prevents the 350k multi-batch path or its empty-scene, determinism, and resize checks on the GTX 650.

The summary calls a missing or incomplete matrix **inconclusive** and returns a non-zero exit code unless the complete core matrix passes. It also fails closed when required analytic fixture views, the teapot capture, or the 350k exact-output A/B/lifecycle record are missing or incomplete. A failed high-load target or a >5% regression is **not met**. A pass does not authorize changing the default renderer; Phase 10 owns that decision.

## Interpretation limits

- The benchmark's presentation metric measures SDL texture update, clear, copy, and present calls; it does not separately measure compositor/vsync latency.
- Native timestamp stages are hardware query durations when supported. Native frame wall time includes command submission, blocking readback, and output copy.
- The hidden-window matrix compares the full renderer call and reports presentation separately. It is not a pure device-execution comparison.
- The approximate memory figure is calculated from declared source buffer layouts; it is not a driver memory counter.
- Phase 8's target report was one run and its PNG collection was not independently reviewed. Do not describe its thresholds as statistically frozen; retain full metrics and image artifacts for review.

## Target-machine qualification result (2026-12-17)

The full Windows release runner completed on the user's NVIDIA GeForce GTX 650 using Vulkan (NVIDIA driver 475.14), with hardware timestamp queries available. The user confirmed that `scripts/summarize_phase9.py` returned **Phase 9 qualification gate: PASS**.

- The all-target test/build stage completed and all analytic fixture, teapot, capacity, and window-matrix captures were produced.
- The two hidden-window matrix repetitions each produced 36 records with zero worker errors. The optional 1920x1080 probes each produced eight records with zero worker errors.
- The predeclared matrix gate passed: the 350,000-sample high-overlap workload at 1280x720 met the at-least-10% p95 improvement requirement, and no other core configuration exceeded the 5% regression limit. Exact per-run values are in the local `results/phase9/REPORT.md`.
- The 325,133-surfel MSH teapot comparison measured 25.418 ms mean / 26.336 ms p95 native GPU wall time including readback, versus 86.216 ms mean / 100.601 ms p95 CPU reference time. Mask IoU was 0.99998354, CPU recall 0.99998354, GPU precision 1.00000000, and mean absolute byte error 0.00036615.
- The 350,000-surfel six-batch A/B produced identical output, passed empty-scene and resize checks, and measured 3.6697% p95 wall-time improvement for grouped passes over per-batch passes. This is a separate, modest command-encoding improvement; it is not the primary native-versus-legacy performance gate.
- Raw PNGs, CSVs, and JSON captures remain local under `results/phase9`; they were not committed. Numerical qualification passed, but the explicit manual visual review of the generated PNGs is still outstanding. No Phase 8 tolerance was changed.

## Acceptance status

- [x] Add opt-in hardware timestamp instrumentation for native WGPU stages.
- [x] Preserve the Phase 8 per-batch dispatch path as a controlled A/B baseline.
- [x] Implement grouped per-stage dispatches without changing shaders, buffers, or output semantics.
- [x] Add 350k A/B with exact output equality, repeat frames, and resize checks.
- [x] Add actual MSH teapot native WGPU profile and CPU-surfel parity capture.
- [x] Extend the same-input hidden-window worker to CPU Pixel, legacy WGPU Pixel, and native WGPU surfel modes.
- [x] Record initialization, geometry generation, renderer load, frame wall, renderer work, presentation, stage timings, adapter metadata, and approximate buffer footprint separately.
- [x] Add repeatable release-mode runner and report summarizer with predeclared gates; failed/incomplete quality or performance evidence returns a non-zero exit code.
- [x] Target Windows `cargo test --all-targets` and release builds pass.
- [x] GTX 650/Vulkan analytic fixture, teapot, 350k A/B, and complete repeated matrix run successfully.
- [ ] Review all output images and confirm quality remains acceptable without changing Phase 8 tolerances.
- [x] Evaluate high-load p95 and regression gates on the same target hardware.

## Out of scope

- Changing the default renderer or selecting the Phase 10 application architecture.
- Removing either CPU or legacy WGPU Pixel reference path.
- Relaxing Phase 7/8 image-quality thresholds to improve speed.
- New renderer features unrelated to measured bottlenecks.
- Rapier/collider work or procedural systems.

## Exit deliverable

A repeatable target-hardware report with raw captures, before/after grouped-pass A/B results, stage profiles, same-input legacy-vs-native p95 comparisons, quality metrics, and a Phase 10 recommendation. The correct recommendation may be to retain native surfels as opt-in only.
