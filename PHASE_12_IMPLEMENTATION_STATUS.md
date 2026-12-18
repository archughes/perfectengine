# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B CPU selector prototype and Phase 12C comparison tooling are implemented. Windows validation reports 78 tests passed. The Thin Limit Slab run verified exact retention but showed no reduction. The Synthetic Cube run at 16 px showed 31.01% reduction only in the front view, with unacceptable image expansion (IoU 0.420, precision 0.420, contour p95 17.49 px); other views had no reduction. The current representative-splat strategy is not qualified for promotion. Smaller thresholds and a footprint-aware collapse rule need investigation. Native WGPU costs and end-to-end performance remain unqualified.  
**Branch:** phase/12-adaptive-surfel-density-visibility  
**Parent commit:** fc9ea6b9c92cb28cd178ce64bab7f5257b15a266  
**Current branch head at this update:** e41807b27b74839570eddd1ce4c1e7209e01956d

## Implemented in the prototype

- Deterministic longest-axis median-split hierarchy over an immutable source surfel array.
- Per-node support sphere enclosing each source surfel's support disk.
- Representative position/normal, conservative normal-cone bound, material-uniformity flag, source range, and stable source-order key.
- Conservative viewport and near-plane pruning with fail-open handling for non-finite projected intermediates.
- View-dependent cluster collapse only for small, same-material, normal-coherent clusters whose view-space depth span remains within tolerance and whose normal cone stays away from the silhouette guard band.
- Stable output ordering, selection statistics, validation, and unit tests covering invalid data, fixed-density behavior, planar collapse, material/normal/depth discontinuities, silhouettes, offscreen/near-plane rejection, and stable order.

## Live application viewer

- The default `perfectengine` application has a top-left FPS badge and a scene dropdown backed by a renderer-independent fixture catalogue.
- The menu includes the Teapot + Cube baseline, individual assets, canonical primitives, Phase 11 geometry/render fixtures, and synthetic benchmark stress cases. `Transparency: Single Layer` is placed on the first dropdown page.
- Selecting a scene replaces the renderer contents. HUD input is separate from camera dragging; wheel scrolling is bounded and context-dependent.
- Qualification inputs use caller-selected sampling error; the live viewer uses coarser sampling where appropriate.
- The default fixed-density renderer path is unchanged. The Phase 12 hierarchy is not enabled by scene selection.

## Phase 12C diagnostics

- Retained `--shape sphere|rounded-box|capsule`; added `--fixture <name>` and `--all-fixtures`.
- Added hierarchy/source-memory/query/reduction statistics and a 32-step selector-membership orbit with Jaccard churn and selected-count deltas.
- Added optional CPU image comparison using the production off-screen oriented-surfel rasterizer across four camera orientations × two light placements. It reports mask IoU, recall, precision, contour p95, byte/shading errors, and comparison time.
- Added optional 32-step temporal comparison of signed per-channel frame-to-frame changes. It reports mean fixed/adaptive motion deltas and mean/p95/max temporal divergence. This is diagnostic only; no perceptual pass threshold has been assigned.
- CPU comparisons measure selector-induced changes relative to fixed-density CPU rendering, not analytic ground truth, native WGPU parity, or end-to-end frame time.
- The all-fixture selector sweep excludes Teapot/Cube asset loading and the transparency fixture because alpha is not represented by the current `Surfel` record.

## Windows validation received

### Test and executable

- `cargo test --all-targets`: the latest user-reported run passed **78 tests, 0 failed**.
- The release `phase12-visibility-benchmark` executable compiled and ran successfully.
- Earlier user-reported validation also built the release `perfectengine` binary and launched the app in Native WGPU mode. The latest 78-test run does not independently repeat that application launch.

### Thin Limit Slab — `-RenderComparison -TemporalComparison`

- Source: 1,172 surfels; hierarchy: 127 nodes.
- Across front, three-quarter, grazing, and rotated views: 1,172 visible fixed-density surfels and 1,172 adaptive outputs; 0% reduction, 0 collapsed clusters, and 0 culled clusters.
- All eight CPU image comparisons were exact: IoU, recall, and precision all 1.0; contour p95 0 px; byte and shading errors 0.
- The 32-step camera sweep showed 0 adjacent selector churn and 0 temporal frame-delta divergence.
- Aggregate query time: 2.234 ms fixed versus 2.228 ms adaptive. This is effectively no performance change and is not evidence of a useful speedup.

Interpretation: this is a successful conservative thin-feature retention result. It is not evidence that the selector reduces work on representative dense geometry. No default thresholds should be relaxed based on this single fixture.

### Synthetic Cube — exploratory 16-pixel threshold, `-RenderComparison`

- Source: 100,000 surfels (3.2 MB source-record estimate); 8,191 hierarchy nodes; hierarchy build 184.085 ms.
- Front view: 68,992 adaptive outputs (31.01% reduction), with 539 collapsed clusters representing 31,547 source surfels.
- Front-view CPU image quality failed badly: mask IoU 0.419939, recall 1.0, precision 0.419939, contour p95 17.493 px, max byte error 255, and mean absolute byte error 1.970832. Candidate coverage was 20,422 pixels versus 8,576 in the fixed-density reference (about 2.38×).
- Three-quarter, grazing, and rotated views all retained 100,000 surfels and produced exact fixed/adaptive CPU images; there was no reduction in those views.
- Across four views: 7.75% aggregate selected-count reduction. Aggregate selector query time was 183.030 ms fixed versus 163.081 ms adaptive (about 10.9% lower), or roughly 41–49 ms per view. Hierarchy build time is additional; source-byte count excludes hierarchy-node overhead.
- The 32-step membership orbit was not accompanied by temporal image comparison. It showed maximum adjacent count delta 31,018 and maximum Jaccard churn 31.93%.

Interpretation: the support sphere is a conservative geometric envelope, but using that envelope as the replacement disk can greatly expand raster coverage. This is a demonstrated image-quality failure, not an acceptable performance tradeoff. The selector currently reduces one view but does not reduce work at other tested orientations. Do not add hysteresis to mask this transition, and do not promote the 16-pixel threshold.

## Not yet qualified

- The Synthetic Cube proves the current 16-pixel representative-disk collapse can over-expand image coverage; a lower threshold or a footprint-aware representative policy must be validated before useful reduction can be claimed.
- The full geometry-backed and synthetic fixture matrix has not yet been reviewed.
- The selector is not connected to the CPU or native WGPU production renderer.
- No analytic-reference or native WGPU fixed-density/adaptive comparison exists.
- GPU re-upload/rebuild, GPU stage, GPU memory, and end-to-end presentation costs have not been measured.
- No production/default behavior has changed.

## Next targeted qualification

Repeat the Synthetic Cube image comparison at a smaller 8-pixel threshold:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Synthetic Cube" -TargetPixels 8 -RenderComparison
```

This is still exploratory, not a proposed default. The 16-pixel experiment failed image quality and should not be followed by temporal testing. At 8 pixels, first inspect whether candidate coverage returns toward the fixed-density image, whether any orientations reduce sample count, and whether selector query time improves. If image error remains unacceptable, investigate a projected-footprint-aware collapse policy (or decline single-disk collapse for these patches) rather than relaxing quality gates. Run temporal comparison only after a threshold passes image review.

The complete `-AllFixtures -RenderComparison` sweep remains pending and is intentionally heavier, especially for the 350k-sphere and 8x-overlap profiles.

Phase 12 still requires image-space temporal review on representative reduced fixtures, native WGPU selection/upload/render comparison, memory/upload accounting, and end-to-end savings before promotion. Fixed-density behavior remains the production reference and fallback.
