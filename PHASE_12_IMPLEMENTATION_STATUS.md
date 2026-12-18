# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B CPU selector prototype and Phase 12C comparison tooling are implemented. The latest completed Windows run passed 79 tests. Four-quadrant proxies improved the first 8 px cube comparison, but the area-equivalent-radius experiment regressed badly: front-view IoU/precision 0.486 and candidate coverage 2.06× the reference. The latest unverified code revision caps each quadrant proxy radius at the maximum original source radius in that subgroup; the conservative support sphere remains separate for culling and cluster acceptance. This new cap requires Windows build/test and image qualification. Native WGPU and end-to-end costs remain unqualified.  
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

### Synthetic Cube — exploratory 8-pixel threshold, `-RenderComparison`

- Source: 100,000 surfels; 8,191 hierarchy nodes; hierarchy build 181.607 ms.
- Front view: 75,788 adaptive outputs (24.21% reduction), with 1,034 collapsed clusters representing 25,246 source surfels.
- Front-view CPU image quality still fails: IoU 0.553290, recall 1.0, precision 0.553290, contour p95 2.000 px, max byte error 255, and mean absolute byte error 1.150973. Candidate coverage is 15,500 pixels versus 8,576 fixed-density pixels (about 1.81×).
- Three-quarter, grazing, and rotated views retain all 100,000 surfels and produce exact CPU images; no reduction occurs in those views.
- Across four views: 6.05% aggregate selected-count reduction. Aggregate selector query time is 168.227 ms fixed versus 162.334 ms adaptive (about 3.5% lower). Hierarchy construction is additional.
- The 32-step membership orbit was not accompanied by temporal image comparison. It reports a maximum adjacent count delta of 24,226 and maximum Jaccard churn of 26.03%.

Interpretation: 8 px is less damaging than 16 px but still expands front-view raster coverage by about 81%, and produces only a 3.5% aggregate query-time improvement. The 8-pixel threshold is also rejected. No temporal comparison, hysteresis, or production integration is justified by these results.

### Synthetic Cube — exploratory 4-pixel threshold, `-RenderComparison`

- Source: 100,000 surfels; 8,191 hierarchy nodes; hierarchy build 214.948 ms.
- All four camera views retained all 100,000 surfels; no clusters collapsed or were culled.
- All eight CPU image comparisons were exact: IoU, recall, and precision 1.0; contour p95 0 px; byte and shading errors 0.
- Aggregate fixed/adaptive query time was 186.780/173.198 ms. With zero selected-count reduction, this is not a meaningful adaptive performance result; hierarchy construction is additional.
- The 32-step membership orbit had zero churn because selection remained fixed density.

Interpretation: 4 px is image-safe only because it causes no reduction. Threshold-only tuning is exhausted for this fixture: 8/16 px reduce counts but fail image quality, while 4 px preserves quality without reducing density.

### Synthetic Cube — four-quadrant representatives, 8-pixel threshold

This is the user-reported Windows result for the four-quadrant prototype before the latest area-equivalent-radius change.

- Source: 100,000 surfels; 8,191 hierarchy nodes; hierarchy build 181.633 ms.
- Front view: 78,890 outputs (21.11% reduction), with 1,034 collapsed clusters representing 25,246 source surfels.
- Front-view CPU image comparison improved substantially over single-disk collapse but still fails a strict fidelity gate: IoU 0.842353, recall 1.0, precision 0.842353, contour p95 1.000 px, max byte error 255, mean absolute byte error 0.266763. Candidate coverage was 10,181 pixels versus 8,576 fixed-density pixels (about 18.7% excess).
- Three-quarter, grazing, and rotated views retained all 100,000 surfels and produced exact CPU images; no reduction occurs in those views.
- Across four views: 5.28% aggregate count reduction. Aggregate selector query time was 189.672 ms fixed versus 183.291 ms adaptive (about 3.4% lower), with hierarchy construction additional.
- The 32-step membership orbit showed maximum adjacent count delta 21,121 and Jaccard churn 28.23%. No temporal image comparison was run.

Interpretation: four spatially distributed representatives improve on a single cluster-wide disk, but the front-view candidate still covers about 19% more pixels than fixed density. Reduction is limited to one camera orientation and does not yet justify temporal qualification or production use.

### Synthetic Cube — area-equivalent quadrant radius, 8-pixel threshold

This user-reported Windows benchmark ran after the area-equivalent proxy-radius revision and passed the then-current 79 tests.

- Source: 100,000 surfels; 8,191 hierarchy nodes; hierarchy build 245.461 ms.
- Front view: 78,890 outputs (21.11% reduction), with 1,034 collapsed clusters representing 25,246 source surfels.
- Front-view CPU image quality regressed: IoU 0.485535, recall 1.0, precision 0.485535, contour p95 2 px, max byte error 255, mean absolute byte error 1.511494.
- Candidate coverage was 17,663 pixels versus 8,576 fixed-density pixels (about 2.06×).
- Three-quarter, grazing, and rotated views retained all 100,000 surfels and produced exact CPU images; no reduction occurs in those views.
- Across four views: 5.28% aggregate count reduction. Fixed/adaptive selector query totals were 243.938/177.198 ms; hierarchy build was 245.461 ms.
- The 32-step membership orbit showed maximum adjacent count delta 21,121 and Jaccard churn 28.23%. No temporal image comparison was run.

Interpretation: the area-equivalent `sqrt(sum(radius²))` formula over-counts overlapping source disk areas; it is not an estimate of their union. It worsened the image result relative to the previous subgroup-support-radius proxy. Reject this radius formula.

### Latest unverified radius experiment

The current branch revision replaces the area-equivalent sum with the maximum original source radius in each quadrant subgroup. This guarantees a representative disk is no larger than the largest source disk it represents. It is an intentionally conservative test and may under-cover the subgroup. The cluster-wide support radius remains the separate bound for culling and cluster acceptance. This change has not yet been Windows-compiled or image-qualified.

## Not yet qualified

- Single-disk Synthetic Cube collapse at 16 px and 8 px over-expands coverage; 4 px retains all samples and produces no reduction. Threshold-only tuning is therefore not a solution. A four-way screen-space proxy prototype has been pushed but is not yet compiled or qualified.
- The full geometry-backed and synthetic fixture matrix has not yet been reviewed.
- The selector is not connected to the CPU or native WGPU production renderer.
- No analytic-reference or native WGPU fixed-density/adaptive comparison exists.
- GPU re-upload/rebuild, GPU stage, GPU memory, and end-to-end presentation costs have not been measured.
- No production/default behavior has changed.

## Next targeted qualification

The latest branch revision changes only the rendered proxy radius:
- For each screen-space quadrant subgroup, `representative.radius = max(source_surfel.radius)`.
- The full cluster `support_radius` remains the culling and projected-size acceptance envelope. It is not used as the render disk radius.
- This deliberately avoids summing overlapping disk areas. It may under-cover spatially extended subgroups, so image comparison is required.

Windows validation:

```powershell
git pull --ff-only
cargo test --all-targets
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Synthetic Cube" -TargetPixels 8 -RenderComparison
```

Review all eight image comparisons, particularly recall, precision, IoU, contour p95, byte error, and candidate pixel count. Also check whether front-view selected count remains reduced and whether any other view begins to reduce. If max-source-radius proxies under-cover, do not simply enlarge them by summing areas; use a raster-footprint/overlap-aware estimate or retain source surfels.

Temporal image comparison remains deferred until image quality is acceptable. Full fixture matrix, native WGPU selection/upload/render costs, memory accounting, and end-to-end performance remain pending.