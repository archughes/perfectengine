# Phase 7 — Renderer Qualification and Evidence

**Status:** Harness implemented; target-hardware capture and threshold review pending  
**Dependency:** Phase 6 integration checkpoint  
**Branch:** phase/07-renderer-qualification

## Goal

Create reproducible evidence to answer whether the oriented-surfel path is geometrically sound, what capabilities it adds, what image quality it produces, and what it costs relative to the existing CPU and WGPU Pixel renderers. Phase 7 does not implement the native WGPU surfel renderer.

## Implemented qualification fixtures

The geometry-benchmark target now includes deterministic image qualification for:

- Analytic sphere.
- Rounded box.
- Capsule.
- Composite union of sphere, rounded box, and capsule (all contain the reference origin, so radial reference generation has one outward crossing per direction).

The geometry sampler's existing unit suite continues to cover CSG union, intersection, and subtraction, including a thin subtractive shell. The teapot is a separate compatibility fixture using the actual repository mesh and texture; it is not used as an analytic quality reference.

## Reference and quality measurements

For each convex/star-shaped render fixture, the benchmark builds a deterministic 65,536-point reference surface by radial bisection against the implicit field. Reference normals use independent closed-form gradients for each analytic primitive; the composite fixture selects the active primitive using the field's material attribution. The reference surface and candidate sample set are both rendered through the production CPU oriented-surfel rasterizer, using a fixed normal-lighting model.

The qualification uses four fixed object orientations (front, three-quarter, grazing, rotated) under two fixed light positions (key and side), for eight view/light cases per fixture. The render reference uses 65,536 surface samples; the separate nearest-neighbor coverage diagnostic uses 2,048 reference points to bound its quadratic work. The capture output includes:

- Directed reference-surface-to-nearest-surfel distance: mean, median, p95, maximum, fraction within target error, and maximum distance relative to target error.
- Normal angular error against field-gradient normals: mean, median, p95, maximum.
- Silhouette IoU, reference recall, candidate precision, false-hole fraction, and symmetric contour distance in pixels.
- Mean absolute shading-byte error over pixels covered by both the dense reference and each renderer; the legacy Pixel value includes its distance-only lighting model and is not a geometry-only comparison.
- Dense reference, candidate surfel, legacy Pixel, surfel-difference, and legacy-Pixel-difference PNG captures.
- A separate teapot parity JSON and three PNGs from the actual application asset loaders, with IoU, byte-level image error, contour distance, preparation cost, and CPU frame timing.
- Renderer preparation cost and per-frame timing summaries.

The dense reference is a high-density sample of the independent implicit-field definition, but both reference and candidate are rasterized by the same CPU surfel renderer. Therefore the image metrics qualify sampling, support coverage, and normals; they do not independently prove that the surfel rasterizer is superior to another rasterization algorithm.

## Performance measurements

The off-screen SurfelFrameRenderer uses production surfel preparation and raster code, prepares surfels once, and reuses depth/color/frame buffers. The quality harness measures steady-state CPU frame time separately from constructor/preparation time.

For the exact same sampled geometry, the legacy CPU Pixel renderer is measured using the calibrated legacy Pixel adapter. Each view/light case reports mean, median, p95, and maximum frame times for both CPU paths; surfel preparation is reported separately.

The existing perfectengine-benchmark worker measures the legacy CPU and WGPU Pixel paths on identical synthetic datasets. The Phase 7 PowerShell runner uses 10k, 100k, and 350k samples, 800x600 and 1280x720 resolutions, and synthetic-sphere/high-overlap scenes. It records adapter, driver, backend, feature, limit, OS, architecture, branch, and commit metadata where available.

GPU times are wall-clock render-call measurements only. GPU execution timestamps are not available in the current worker and must not be inferred from those numbers.

## Run the full target-device qualification

From Windows PowerShell at the repository root:

    git switch phase/07-renderer-qualification
    git pull --ff-only
    .\scripts\qualify-phase7.ps1

This performs:

1. cargo test --all-targets.
2. Release builds of geometry-benchmark and perfectengine-benchmark.
3. Quality and CPU frame-time capture for all four fixtures, four object orientations, and two light positions (eight cases per fixture).
4. Numerical teapot parity capture using the actual MSH/texture assets, application camera/light defaults, and legacy distance-only lighting.
5. Legacy CPU/WGPU Pixel performance matrix.
6. Consolidated results/phase7/REPORT.md.

Use -SkipGpuMatrix only for a CPU-only qualification iteration. It leaves the WGPU acceptance item pending.

All raw outputs are written under results/phase7 and remain ignored by Git. The quality JSON includes commit_sha; the performance environment file includes commit, branch, platform, architecture, and run configuration.

## Acceptance status

### Implemented in source

- [x] Fixed analytic primitives and composite-union render fixtures.
- [x] Existing sampler tests cover CSG union, intersection, subtraction, and thin-shell geometry.
- [x] Off-screen oriented-surfel render path reuses prepared surfels and framebuffer allocations.
- [x] Deterministic captures and machine-readable quality/performance JSON.
- [x] Silhouette IoU, precision/recall, false-hole fraction, symmetric contour distance, coverage, normal, and shading metrics for both the oriented-surfel and legacy Pixel outputs.
- [x] Four fixed object orientations under two fixed light positions, yielding eight view/light cases per fixture.
- [x] Same-geometry CPU Pixel versus CPU oriented-surfel frame timing; preparation is separate.
- [x] Actual teapot MSH/texture parity capture with matching camera, light, and distance-only surfel lighting.
- [x] Legacy CPU/WGPU synthetic benchmark matrix with hardware and commit metadata.
- [x] Consolidated report generator and PowerShell runner.

### Requires target-machine execution/review

- [ ] cargo test --all-targets and release builds pass on Windows.
- [ ] All four quality fixture runs complete and produce non-empty captures/results.
- [ ] Legacy CPU and WGPU performance matrix completes on the GTX 650 target; adapter limitations/errors are documented.
- [ ] Review the deterministic teapot parity capture and freeze a numerical tolerance for mask overlap, contour distance, and pixel error.
- [ ] Run-to-run variance and baseline noise are reviewed.
- [ ] Numerical, image-quality, and performance thresholds are frozen before Phase 8.
- [ ] A concise report identifies demonstrated wins, regressions, and unproven claims.

## Exit gate

Phase 7 is complete only after the target-device runner has produced reviewed results and thresholds are recorded here. No quality or performance improvement is claimed merely because the teapot appears equivalent.

## Out of scope

- Native WGPU oriented-surfel rendering.
- Renderer optimization.
- Changing the default renderer or removing the legacy fallback.
- Rapier/collider work or procedural systems.
