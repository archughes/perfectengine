# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B CPU selector prototype and Phase 12C comparison tooling are implemented. The latest user-reported Windows run passed 79 tests and qualified maximum-source-radius quadrant proxies on Synthetic Cube at 8 px. Front-view agreement improved to 0.964 IoU with 0.966 recall and 0.998 precision, but reduction remains limited to one orientation and aggregate query-time improvement is only about 1.2%. The newest unverified benchmark-tool update separates alpha/coverage maxima from shared-pixel RGB maxima and adds batched fixture selection. Native WGPU and end-to-end costs remain unqualified.
**Branch:** phase/12-adaptive-surfel-density-visibility  
**Parent commit:** fc9ea6b9c92cb28cd178ce64bab7f5257b15a266  
**Latest code revision tested:** 4204064320a97991191df719b65dd6846dd4e612  \
**Documentation updates:** follow this validation record.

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

### Latest tested radius cap — Synthetic Cube, 8-pixel threshold

This is the latest user-reported Windows run, after the maximum-source-radius-per-quadrant change.

- `cargo test --all-targets`: **79 passed, 0 failed**.
- The release `phase12-visibility-benchmark` executable compiled and ran successfully.
- Fixture construction: 2.914 ms. Source: 100,000 surfels (3.2 MB source-record estimate); 8,191 hierarchy nodes; hierarchy construction: 182.866 ms.
- Front view: 78,890 adaptive outputs (21.11% reduction), with 1,034 collapsed clusters representing 25,246 source surfels.
- Both front-lighting comparisons reported mask IoU **0.963933**, reference recall **0.966068**, candidate precision **0.997712**, contour p95 **0 px**, max byte error **255**, and 8,304 candidate pixels versus 8,576 reference pixels.
  - Front-key: mean byte error 0.051830, mean shading byte error 0.020599, 1,731 differing bytes.
  - Front-side: mean byte error 0.051548, mean shading byte error 0.008449, 1,427 differing bytes.
- The three-quarter, grazing, and rotated views retained all 100,000 surfels (0% reduction) and produced exact CPU image comparisons under both lights: IoU/recall/precision 1.0, contour p95 0 px, and zero byte/shading differences.
- Across four views: 400,000 visible source samples and 378,890 adaptive outputs, for **5.28% aggregate selected-count reduction**.
- Aggregate selector query time: **176.358 ms fixed vs. 174.234 ms adaptive** (about 1.2% lower). Per-view results were mixed: front 39.396/39.399 ms, three-quarter 39.720/43.696 ms, grazing 47.749/49.055 ms, rotated 49.494/42.084 ms. Hierarchy build time is additional.
- The 32-step membership orbit reported maximum adjacent count delta **21,121** and maximum Jaccard churn **28.14%**. Selection alternates between roughly 78.9k and 100k outputs at threshold crossings. No temporal image comparison was run.

Interpretation: maximum-source-radius proxies reverse most of the area-sum regression. Compared with the area-equivalent-radius run, front-view IoU rises from 0.485535 to 0.963933, and candidate coverage falls from 17,663 to 8,304 pixels (the fixed reference has 8,576). The new result has high precision and no measured contour displacement, but recall is 0.966, so some reference mask pixels are still absent. The aggregate max-byte error remains 255, but this metric includes the leading alpha/coverage byte as well as RGB and therefore cannot identify whether the maximum came from coverage or shading. The new benchmark output separates max alpha error from max RGB error on shared covered pixels; those fields are pending Windows qualification. Treat this as a promising image-quality improvement, not as a formally passing quality gate until project tolerances for recall, alpha coverage, and shared-pixel RGB error are explicit.

The selector still reduces count only in the front view. Aggregate query time improves by only about 1.2%, while per-view timing is mixed and hierarchy construction adds 182.866 ms. This is not a demonstrated performance win. The orbit's 28.14% membership churn remains a camera-threshold diagnostic, not proof of perceptual popping; do not add hysteresis solely from it.

## Not yet qualified

- Single-disk Synthetic Cube collapse at 16 px and 8 px over-expands coverage; 4 px retains all samples and produces no reduction. Threshold-only tuning is therefore not a solution. A four-way screen-space proxy prototype has been pushed but is not yet compiled or qualified.
- The full geometry-backed and synthetic fixture matrix has not yet been reviewed.
- The selector is not connected to the CPU or native WGPU production renderer.
- No analytic-reference or native WGPU fixed-density/adaptive comparison exists.
- GPU re-upload/rebuild, GPU stage, GPU memory, and end-to-end presentation costs have not been measured.
- No production/default behavior has changed.

## Next targeted qualification

The maximum-source-radius quadrant revision has passed the focused Synthetic Cube 8 px Windows test and CPU image comparison. The newest comparison-metric and fixture-batch tooling changes are unverified on Windows.

The comparison output now distinguishes:
- `max_alpha_error`: largest difference in the leading alpha/coverage byte across all pixels.
- `max_shading_byte_error`: largest RGB-channel difference among pixels covered by both fixed and adaptive frames.
- `max_byte_error`: existing maximum across all four stored bytes, retained as a broad aggregate.

This is needed because the renderer's stored pixel layout is `[alpha, red, green, blue]`; a max byte error of 255 can be caused by a coverage mismatch and must not automatically be described as a shading outlier.

The PowerShell script now accepts `-Fixtures` to build and compare a selected fixture batch in one test/build invocation. The next representative set covers curved and sharp surfaces, thin geometry, material/depth overlap, internal cavities/channels, and large surfel footprints:

```powershell
git pull --ff-only
.\scripts\benchmark-phase12-visibility.ps1 -Fixtures @(
    "Sphere",
    "Hard Edge Box",
    "Thin Cross",
    "Overlap Lobes",
    "Depth Scale",
    "Closed Cavity Shell",
    "Enclosed Channel",
    "Benchmark: Large Splats"
) -TargetPixels 8 -RenderComparison
```

Review the output fixture-by-fixture. The important questions are whether the selector reduces counts on curved and complex geometry, whether recall/precision remain acceptable, whether alpha and RGB maxima tell different stories, and whether aggregate query savings justify hierarchy build costs. Do not run temporal comparison until image quality is evaluated on these representative fixtures. Keep fixed-density as the production renderer and fallback.
