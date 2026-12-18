# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B CPU selector prototype and Phase 12C comparison tooling are implemented. Windows validation now reports 78 tests passed, and the focused Thin Limit Slab image/temporal benchmark completed successfully. That fixture retained all visible surfels in every view, producing identical fixed/adaptive images and zero temporal divergence; it validates conservative retention but demonstrates no performance reduction. Dense planar reduction, the full fixture matrix, native WGPU costs, and end-to-end performance remain unqualified.  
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

## Not yet qualified

- A dense, planar workload has not yet demonstrated nonzero adaptive reduction with acceptable image error.
- The full geometry-backed and synthetic fixture matrix has not yet been reviewed.
- The selector is not connected to the CPU or native WGPU production renderer.
- No analytic-reference or native WGPU fixed-density/adaptive comparison exists.
- GPU re-upload/rebuild, GPU stage, GPU memory, and end-to-end presentation costs have not been measured.
- No production/default behavior has changed.

## Next targeted qualification

Run a synthetic planar cube with an exploratory threshold large enough to include clusters of the fixture's authored surfels:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Synthetic Cube" -TargetPixels 16 -RenderComparison
```

This is a diagnostic threshold experiment, not a proposed default. Review selected-count reduction, every view's mask/contour/shading errors, and query time. Only if it demonstrates useful reduction without unacceptable image changes, run:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Synthetic Cube" -TargetPixels 16 -TemporalComparison
```

Then run the complete fixture sweep with `-AllFixtures -RenderComparison`. That matrix is intentionally heavier, especially for the 350k-sphere and 8x-overlap profiles.

Phase 12 still requires image-space temporal review on representative reduced fixtures, native WGPU selection/upload/render comparison, memory/upload accounting, and end-to-end savings before promotion. Fixed-density behavior remains the production reference and fallback.
