# Phase 7 — Renderer Qualification and Evidence

**Status:** First target-Windows run completed successfully; repeatability review and threshold freeze pending  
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

## First target-Windows run — commit `10e1fa41ead4c6bb21b7a7129fdcd3ee28d228b7`

The user-reported full runner completed on this commit: all test/build steps passed, all four analytic fixtures and the actual teapot asset parity run produced results, and the CPU/WGPU matrix wrote 24 records with zero configuration errors. The consolidated local report was generated under `results/phase7/REPORT.md`; raw results and images remain local and are not part of this repository.

| Fixture | Surfels | Generation mean (ms) | Coverage p95 | Coverage max | Fraction within 0.15 |
|---|---:|---:|---:|---:|---:|
| Sphere | 5,958 | 71.68 | 0.03149 | 0.04168 | 100% |
| Rounded box | 6,690 | 127.21 | 0.02853 | 0.03720 | 100% |
| Capsule | 2,058 | 38.52 | 0.03144 | 0.04200 | 100% |
| Composite | 5,919 | 464.53 | 0.03006 | 0.04358 | 100% |

The first-run CPU oriented-surfel path was faster than the same-geometry legacy CPU Pixel path in every reported view, with mean-frame ratios from 6.40x to 26.50x. The actual teapot compatibility capture reported mask IoU 0.986826, mean byte error 0.562, symmetric contour p95 1 pixel, and a 1.41x mean CPU frame-time ratio. These are observations from one run, not frozen acceptance thresholds or claims about WGPU surfels.

Items requiring review rather than automatic acceptance:
- Rounded-box aligned/rotated views include low IoU cases around 0.961 and contour p95 values up to 44.38 pixels; inspect the associated captures and decide whether this is acceptable footprint behavior or a sampling/raster issue.
- Capsule front views have reference recall around 0.981 (about 1.9% false-hole fraction).
- Composite normal error has a low p95 (0.0198 degrees) but a 31.26-degree maximum. The maximum needs inspection at the material boundary before choosing a normal-error tolerance.
- Flat-field primitive queries were slower than tree queries in this run (speedup ratios 0.65–0.68); composite flat queries were only about 1.02–1.16x faster. Do not make a blanket flat-query performance claim.
- Per-record surfel storage is 32 bytes versus 36 bytes for legacy pixels, but measured allocation capacities were larger for the surfel vectors in all four fixtures. Do not claim lower total allocation from record size alone.
- The teapot numerical metrics are strong, but its PNGs have not yet been visually reviewed in this repository workflow. The full local report/environment metadata and a repeat run are still needed to assess adapter identity and baseline noise.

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

- [x] cargo test --all-targets and release builds pass on Windows (first target run).
- [x] All four quality fixture runs complete and produce non-empty captures/results (first target run).
- [x] Legacy CPU/WGPU matrix completes with 24 records and zero configuration errors (first target run); inspect the report's adapter metadata before freezing the target-device baseline.
- [ ] Visually review the deterministic teapot parity capture and freeze numerical tolerances for mask overlap, contour distance, and pixel error.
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
