# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** The max-source-radius quadrant proxy has promising but incomplete Synthetic Cube image fidelity, with only 5.28% aggregate reduction and no demonstrated performance win. Geometry-backed fixtures and two Large Splats diagnostics retain full density even after relaxing depth span and, in the second run, normal-cone coherence. The selector has not demonstrated useful general-purpose reduction. Production defaults and renderer remain unchanged; native WGPU and end-to-end costs remain unqualified.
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

## Representative Phase 11 fixture batch — default 8 px / 0.005 depth span

The latest user-reported Windows run after adding separated alpha/RGB metrics:

- `cargo test --all-targets`: **80 passed, 0 failed**.
- The release benchmark compiled and ran.
- All eight selected fixtures completed the four-view × two-light CPU comparison (64 image comparisons).
- **Every fixture retained its full visible surfel count in every view.** No clusters collapsed or were culled. All 64 CPU comparisons were exact: IoU/recall/precision 1.0, contour p95 0 px, and zero aggregate, alpha, and shared-pixel shading error.
- Per-fixture outcomes:

| Fixture | Source surfels | Aggregate query fixed/adaptive (ms) | Hierarchy build (ms) | Reduction |
|---|---:|---:|---:|---:|
| Sphere | 5,067 | 10.359 / 10.572 | 6.114 | 0% |
| Hard Edge Box | 4,078 | 18.743 / 7.782 | 4.854 | 0% |
| Thin Cross | 2,806 | 4.223 / 4.447 | 3.081 | 0% |
| Overlap Lobes | 4,972 | 16.261 / 10.926 | 6.324 | 0% |
| Depth Scale | 3,406 | 6.281 / 4.604 | 3.661 | 0% |
| Closed Cavity Shell | 2,817 | 4.627 / 4.705 | 2.679 | 0% |
| Enclosed Channel | 3,356 | 6.504 / 5.851 | 3.277 | 0% |
| Benchmark: Large Splats | 100,000 | 246.550 / 255.261 | 344.570 | 0% |

The timing differences where counts remain identical are query traversal measurements, not draw-work reductions. They are likely sensitive to timing noise and cache/order effects; they do not establish an optimization. The Large Splats workload is the clearest warning: the selector retained 100,000 outputs, ran slightly slower than fixed selection in aggregate, and paid an additional 344.570 ms to build its hierarchy.

Interpretation: the selector is currently very conservative and does not generalize its only demonstrated collapse behavior from planar synthetic Cube patches to curved, sharp-edged, thin, multi-layer, cavity, channel, or large-footprint workloads. The exact image comparisons here are trivial retention results, not evidence that the proxy representation is generally image-safe.

The default `maximum_depth_span_world_units` is 0.005. This is a plausible gate preventing curved surface patches from collapsing, but the batch alone does not prove it is the sole blocker; projected support diameter, normal-cone coherence, and silhouette protection can also reject nodes.

## Benchmark-only depth-span experiment control

A new option exposes the adaptive selector's maximum depth-span gate in the qualification harness:
- PowerShell: `-MaximumDepthSpan`, default `0.005`.
- Rust benchmark: `--maximum-depth-span`, default `0.005`.
- The default `SelectionConfig` and production behavior are unchanged. The fixed-density baseline still uses a near-zero projected-size threshold and is not relaxed.
- This option makes it possible to test whether curved fixtures can collapse at a controlled larger depth span while measuring the resulting image error. The tool update has not yet been Windows-compiled or tested.

Focused diagnostic runs after pulling the latest branch:

```powershell
# Curved surface: isolate whether the 0.005 depth-span gate blocks 8 px clusters.
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 8 -MaximumDepthSpan 0.25 -RenderComparison

# Large source footprints: allow a threshold large enough to consider 8–16 unit radii.
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Large Splats" -TargetPixels 24 -MaximumDepthSpan 0.5 -RenderComparison
```

These are deliberately diagnostic, not proposed production settings. Reject a relaxed setting if it creates unacceptable mask recall/precision, contour displacement, alpha coverage, or shared-pixel RGB error. If neither run collapses clusters, the next variables to isolate are normal-cone coherence and projected support diameter; do not change several gates at once.

## Large Splats — relaxed depth span, 24 px / 0.5 world units

Latest user-reported Windows validation:
- Test executables: main app **103 passed**, general benchmark **53 passed**, Phase 12 benchmark **80 passed**; **236 test executions passed, 0 failed**.
- Release Phase 12 benchmark ran successfully.
- Source: 100,000 surfels (3.2 MB source-record estimate), 8,191 hierarchy nodes.
- Hierarchy build: **301.911 ms**.
- All four camera views retained all 100,000 visible source surfels; no clusters collapsed or were culled.
- All eight CPU fixed/adaptive comparisons were exact: IoU/recall/precision 1.0, contour p95 0 px, max alpha error 0, max shared-pixel RGB error 0, and max aggregate byte error 0.
- Orbit selection remained at 100,000 for all 32 steps with zero count delta and zero Jaccard churn.
- Aggregate query: **295.475 ms fixed vs. 304.273 ms adaptive** (adaptive about 3.0% slower), before hierarchy construction.
- Per-view query (fixed/adaptive ms): front 106.671/136.585; three-quarter 72.931/53.246; grazing 57.904/63.675; rotated 57.969/50.767.

Interpretation: increasing the depth-span limit from 0.005 to 0.5 and projected threshold to 24 px still did not enable one collapse on this large-footprint spherical workload. The strict default depth-span gate is therefore not the only obstacle. The unchanged normal-cone threshold (0.985), silhouette guard, and support-diameter test remain potential blockers. Because output stayed full density, exact images are again a retention result rather than proxy quality evidence. Adaptive query was slower and hierarchy construction was an additional 301.911 ms; this setting has no performance utility.

## Benchmark-only normal-cone experiment control

The benchmark now exposes:
- PowerShell: `-MinimumNormalCosine`, default `0.985`.
- Rust benchmark: `--minimum-normal-cosine`, default `0.985`.
- The option overrides only the adaptive benchmark's `SelectionConfig`. The shared default, production renderer path, fixed-density baseline, and silhouette guard are unchanged.
- This update has not yet been Windows-compiled or tested.

Next isolated tests:
```powershell
# Depth-only test on a curved surface, keep the default normal cone.
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 8 -MaximumDepthSpan 0.25 -MinimumNormalCosine 0.985 -RenderComparison

# Normal-cone test on the large-footprint workload, retain the already-tested relaxed depth span.
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Large Splats" -TargetPixels 24 -MaximumDepthSpan 0.5 -MinimumNormalCosine 0.90 -RenderComparison
```

A 0.90 normal cosine is deliberately permissive and diagnostic only (about a 26-degree cone half-angle). The silhouette guard remains active, but image metrics must still be checked carefully. Do not make either experiment value a default based on sample-count reduction alone.

## Not yet qualified

- Single-disk Synthetic Cube collapse at 16 px and 8 px over-expands coverage; 4 px retains all samples and produces no reduction. Threshold-only tuning is therefore not a solution. A four-way screen-space proxy prototype has been pushed but is not yet compiled or qualified.
- Representative geometry-backed fixtures have now been sampled, but the default 8 px configuration produced no reduction on any of the eight tested fixtures. The full geometry-backed and synthetic fixture matrix remains unreviewed.
- The selector is not connected to the CPU or native WGPU production renderer.
- No analytic-reference or native WGPU fixed-density/adaptive comparison exists.
- GPU re-upload/rebuild, GPU stage, GPU memory, and end-to-end presentation costs have not been measured.
- No production/default behavior has changed.

## Next targeted qualification

The maximum-source-radius quadrant revision and separated image metrics have passed Windows tests. The newest benchmark-only normal-cone override is not yet Windows-compiled or tested.

The comparison output now distinguishes:
- `max_alpha_error`: largest difference in the leading alpha/coverage byte across all pixels.
- `max_shading_byte_error`: largest RGB-channel difference among pixels covered by both fixed and adaptive frames.
- `max_byte_error`: existing maximum across all four stored bytes, retained as a broad aggregate.

This is needed because the renderer's stored pixel layout is `[alpha, red, green, blue]`; a max byte error of 255 can be caused by a coverage mismatch and must not automatically be described as a shading outlier.

The PowerShell script accepts `-Fixtures` for selected fixture batches and `-MinimumNormalCosine` for a benchmark-only normal-cone override. The representative eight-fixture batch has now completed, with no reductions. The next experiment isolates depth on Sphere and normal coherence on Large Splats:

```powershell
git pull --ff-only
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 8 -MaximumDepthSpan 0.25 -MinimumNormalCosine 0.985 -RenderComparison
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Benchmark: Large Splats" -TargetPixels 24 -MaximumDepthSpan 0.5 -MinimumNormalCosine 0.90 -RenderComparison
```

The first command isolates depth span on a curved fixture with default normal coherence. The second isolates normal-cone coherence on Large Splats after depth span has already been relaxed. Review sample reduction, all eight image comparisons, alpha/RGB maxima, and hierarchy/query costs. Do not run temporal comparison until useful reduction occurs with acceptable image fidelity. Keep fixed-density as the production renderer and fallback.


## Large Splats — relaxed depth and normal-cone diagnostics

Two additional user-reported Windows runs tested the 100,000-surfel Large Splats fixture. Both retained every source surfel in all four camera views; all eight CPU comparisons in each run were exact, and the 32-step orbit remained at 100,000 selections with zero churn.

### Depth relaxed, normal cone at default

- Parameters: target projected support 24 px; maximum depth span 0.5 world units; default minimum normal cosine (0.985).
- Main app tests: **103 passed**; general benchmark tests: **53 passed**; Phase 12 benchmark tests: **80 passed**. No failures.
- Hierarchy build: **301.911 ms**.
- Aggregate query: **295.475 ms fixed vs. 304.273 ms adaptive** (adaptive about 3.0% slower), excluding hierarchy construction.
- No clusters culled or collapsed; selected count remained 100,000 per view.
- All eight images were exact: IoU, recall, precision 1.0; zero alpha, shared-pixel RGB, and aggregate byte error.

### Depth and normal cone both relaxed

- Parameters: target projected support 24 px; maximum depth span 0.5 world units; minimum normal cosine **0.90** (benchmark override only).
- Phase 12 benchmark tests: **80 passed**, 0 failed; release benchmark compiled and ran.
- Hierarchy build: **618.400 ms**.
- Aggregate query: **269.996 ms fixed vs. 258.152 ms adaptive** (about 4.4% lower), excluding hierarchy construction. Per-view timings were mixed.
- Again, no clusters were culled or collapsed; all views retained 100,000 samples.
- All eight images were exact, and the 32-step orbit showed zero count delta and zero Jaccard churn.

Interpretation: relaxing the normal-cone threshold from 0.985 to 0.90 did not activate collapse on Large Splats. The modest aggregate query-time difference in the second run is not a useful optimization result: selected work is identical, per-view timings vary, and hierarchy construction costs 618.4 ms. The first run was slower even before hierarchy cost. Exact image comparisons only confirm unchanged full-density output.

This rules out depth span and normal coherence as the sole blockers for this fixture. The remaining gates include projected support diameter and silhouette protection, or the hierarchy's cluster geometry may simply be unsuitable for this large-footprint distribution. Do not relax more gates simultaneously. Keep the selector experimental and fixed-density production path unchanged.

Next useful diagnostic: inspect selector rejection counters/reasons per hierarchy depth and view, especially projected support diameter and silhouette rejection. Add instrumentation before further threshold tuning; do not keep sweeping permissive values without evidence about which gate is blocking collapse.

## Selector rejection diagnostics

Added opt-in first-failure diagnostics to the experimental selector via `select_with_diagnostics`. The ordinary `select` path leaves diagnostic vectors empty and avoids diagnostic counter updates/allocations. The benchmark runs a separate diagnostic selection after each timed adaptive selection, so instrumentation does not contaminate fixed/adaptive query timings.

- Every diagnostic pass records visited nodes by hierarchy depth.
- Culled nodes are counted separately and are not assigned a coherence rejection.
- Visible, non-culled nodes record exactly one first-failing gate: depth span, too few sources, material mismatch, normal cone, projected support diameter, silhouette guard, or invalid representative normal.
- Accepted collapses are counted separately.
- The benchmark emits only non-empty per-depth rows for each camera view, keeping output compact.
- Added one focused unit test verifying deterministic first-failure attribution for a mixed-material root cluster.

These counters explain why a node was not collapsed; they do not prove that relaxing a gate would produce an acceptable proxy. In particular, a first-failure count hides later gates that might also reject the same node. Use the results to identify the earliest bottleneck, then isolate one gate at a time. The production renderer and default selection settings remain unchanged.

Windows qualification is pending. Run the small diagnostic first:

```powershell
cargo test --bin phase12-visibility-benchmark rejection_diagnostics_count_first_failure_at_each_visited_depth
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 8 -RenderComparison
```

If the focused test passes, use the per-view `gate_depth` rows to choose one follow-up fixture/gate experiment. Avoid another full fixture sweep until the counters identify a useful target.

## Sphere rejection diagnostics — default depth-span limit

User-reported Windows qualification after adding opt-in diagnostics:

- Focused test `rejection_diagnostics_count_first_failure_at_each_visited_depth`: **1 passed**.
- The script's `cargo test --all-targets` completed successfully:
  - geometry benchmark: **125 passed**
  - main app: **104 passed**
  - general benchmark: **53 passed**
  - Phase 12 benchmark: **81 passed**
- Release benchmark ran successfully for Sphere: 5,067 source surfels, 511 hierarchy nodes, 11.528 ms hierarchy build.
- In all four views, all 511 nodes were reached and visible. Every node's first rejection was **depth span**. Counts by depth were 1, 2, 4, 8, 16, 32, 64, 128, and 256, respectively.
- No nodes were rejected first by source count, material, normal cone, projected diameter, or silhouette. No nodes collapsed or were culled.
- All eight CPU images were exact because adaptive selection retained full density. Orbit selection stayed at 5,067 with zero churn.
- Aggregate query time was 11.215 ms fixed versus 11.191 ms adaptive; with zero reduction, this is not a useful optimization result.

Interpretation: for this Sphere fixture under the default 0.005 depth-span threshold, depth span is conclusively the first failing gate at every visited node. This does not show that depth span is the only issue once it is relaxed, nor does it generalize to Large Splats, where a 0.5 depth span plus a 0.90 normal cosine still produced no collapse.

The PowerShell harness now accepts `-SkipTests` to avoid rerunning the full test suite during focused parameter diagnostics. Next isolate depth span only, keep the other selector settings unchanged, and omit image comparison until the counters show at least one accepted collapse:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 8 -MaximumDepthSpan 0.25
```

If this run reports accepted nodes, rerun that exact configuration with `-RenderComparison` before judging it useful. If depth span remains the first rejection throughout, increase only this diagnostic limit once more; do not loosen normal, projected-size, or silhouette gates together.

## Sphere rejection diagnostics — depth-span limit 0.25

User-reported focused release run, with tests skipped because the preceding full suite had passed:

- Parameters: target projected support 8 px; maximum depth span 0.25; minimum normal cosine 0.985.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.954 ms.
- In each of four views, the complete visible tree was traversed (511 nodes). Every node still failed first at depth span: 1, 2, 4, 8, 16, 32, 64, 128, and 256 nodes at depths 0–8.
- No nodes reached later gates, collapsed, or were culled. Selected count remained 5,067 in every view.
- Aggregate query timing was 13.651 ms fixed versus 9.323 ms adaptive, but selected counts were identical and timing-only differences are not a useful optimization result.

Interpretation: raising the depth-span limit from 0.005 to 0.25 did not clear the gate for any Sphere cluster. Next use one deliberately permissive depth-span-only probe (4.0 world units) to expose the next first-failure gate. This is diagnostic only: do not treat any resulting collapse as acceptable without image comparison, and do not change the default.

## Sphere rejection diagnostics — depth-span limit 4.0

User-reported focused release run:

- Parameters: target projected support 8 px; maximum depth span 4.0; minimum normal cosine 0.985.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 8.092 ms.
- No nodes collapsed in any view; output remained 5,067 surfels.
- Front view: depth-span was still the first rejection for 249 leaf nodes at depth 8; projected support diameter was the first rejection for the other 7. Every ancestor at depths 0–7 still failed depth span.
- Three-quarter, grazing, and rotated views: all 256 leaf nodes and every ancestor still failed depth span.
- No visible node was culled. No node reached normal-cone or silhouette evaluation as its first rejection.
- Images were not rendered in this selector-only run. Orbit membership remained unchanged at 5,067.

Interpretation: 4.0 world units still does not clear depth span for nearly all Sphere nodes. The 7 front-view leaf nodes that pass depth span then fail projected support diameter. Another arbitrary depth-span increase would obscure the scale of the geometry rather than explain it.

The diagnostics are being extended to report actual maximum depth span, maximum projected support diameter, and minimum normal-cone cosine at each hierarchy depth. Use those measured values to select a bounded follow-up threshold rather than guessing. The numeric diagnostic extension has been pushed but is pending Windows compilation/qualification.

## Numeric first-failure measurements

The selector's opt-in diagnostics now additionally report, per view and hierarchy depth:
- maximum measured view-space AABB depth span (world units),
- maximum conservative projected support diameter (pixels),
- minimum normal-cone cosine.

These measurements are collected only by `select_with_diagnostics`; the timed `select` path remains unchanged. The corresponding CSV columns were added to the Phase 12 benchmark. This extension is pending the focused Windows test and one-fixture release run; prior 4.0 results above predate these numeric columns.

## Numeric Sphere gate measurements — depth-span limit 4.0

User-reported Windows release output after adding numeric diagnostics:

- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.565 ms.
- The benchmark ran successfully in all four views; no nodes collapsed or were culled.
- At the front view's depth-8 leaves, 249 nodes failed depth span and 7 proceeded to fail projected support diameter. At depth 0–7, every node failed depth span.
- In the other three views, every node at every depth failed depth span.
- Across all four views, the largest measured depth span at each level was:

| Depth | Maximum depth span (world units) | Maximum projected support diameter (px) | Minimum normal-cone cosine |
|---:|---:|---:|---:|
| 0 | 300.721 | 124.004 | -0.999603 |
| 1 | 245.355 | 136.977 | -0.009273 |
| 2 | 219.622 | 147.670 | 0.021433 |
| 3 | 151.491 | 107.866 | 0.570861 |
| 4 | 132.942 | 94.494 | 0.686392 |
| 5 | 97.303 | 67.409 | 0.854448 |
| 6 | 65.669 | 49.176 | 0.929138 |
| 7 | 53.942 | 40.013 | 0.955772 |
| 8 | 35.242 | 31.098 | 0.975689 |

The measurements are extrema across all visible nodes at a given depth, not paired per-node records. The minimum normal-cone values do not mean the normal gate was the first rejection; in this run the recorded first failures were depth span, or projected diameter for seven front-view leaves.

Interpretation: the 4.0 depth limit is substantially below the measured AABB depth spans. A single threshold of **301** should clear the observed depth-span maxima across all depths and views, allowing the diagnostic to expose the next gates. This is an intentionally permissive diagnostic value, not a production recommendation. The next probe should keep target pixels at 8 and normal cosine at 0.985, and should omit image comparisons until accepted collapses are reported.

The new numeric-diagnostic unit test initially failed because its synthetic mixed-material test fixture is planar, so its correct depth span is exactly zero. The assertion has been corrected to expect zero and to verify a perfectly coherent normal cone. The corrected test is pending Windows execution.

## Sphere — depth span 301 exposes normal cone and projected diameter

User-reported Windows result after correcting the planar diagnostic test:

- Focused diagnostic test: **1 passed**.
- Parameters: Sphere, target projected support 8 px, maximum depth span 301, minimum normal cosine 0.985.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.965 ms.
- No nodes collapsed or culled; each view retained all 5,067 surfels.
- In every view, depths 0–7 failed first at normal-cone coherence (1, 2, 4, 8, 16, 32, 64, and 128 nodes).
- At depth 8, all 256 leaf nodes were rejected: 26 by normal cone and 230 by projected support diameter.
- No node reached the silhouette guard as its first rejection.

Interpretation: the 301 depth-span limit successfully exposed the normal-cone and projected-diameter gates. The selector is still retaining full density. The reported minimum normal-cone cosine alone is not enough to select a useful diagnostic threshold; the maximum normal-cone cosine per depth has now been added to establish the threshold needed to admit at least some nodes. This field is pending Windows compilation and execution.

Next keep the diagnostic isolated: run the focused test, then one Sphere selector-only benchmark with depth span 301 and defaults unchanged otherwise. Use the new maximum normal-cone column to choose a single lower diagnostic threshold. Do not run a large sweep or enable image comparison until a collapse is reported.

## Sphere — depth span 301, normal threshold 0.985

User-reported Windows qualification after adding maximum normal-cone measurements:

- Focused diagnostic test: **1 passed**.
- Release Sphere benchmark completed: 5,067 source surfels; 511 hierarchy nodes; hierarchy build 5.465 ms.
- In each view, depths 0–7 had every node rejected first by normal-cone coherence.
- At depth 8, 26 nodes failed normal-cone coherence and 230 failed projected support diameter. No nodes were accepted or collapsed; no nodes were culled.
- Across all four views, depth-8 normal-cone cosine ranged from **0.975689 to 0.993766**. Depth-7 maximum was **0.983988**, below the current 0.985 threshold. The maximum at each coarser depth was lower still.
- Selected count remained 5,067 in every view. No image comparison was run.

Interpretation: a normal threshold of **0.975** is a useful next isolated diagnostic: it is just below the smallest measured depth-8 normal-cone cosine, while leaving projected diameter (8 px), depth span (301), and silhouette guard unchanged. This should move the depth-8 nodes to the projected-diameter check and show whether any are small enough to collapse. It is not a proposed production threshold. The existing minimum/maximum cosine values are extrema across nodes per depth, not a per-node histogram.

## Sphere — depth span 301, normal cosine 0.975, projected target 8 px

User-reported Windows release run:

- Parameters: maximum depth span 301; minimum normal cosine 0.975; projected support target 8 px.
- No nodes were culled or collapsed; all views retained 5,067 source surfels.
- In each view, depths 0–6 failed normal-cone coherence at every node.
- At depth 7, 47 of 128 nodes failed normal-cone coherence; the other 81 proceeded and failed projected diameter.
- At depth 8, all 256 nodes passed normal-cone coherence and failed projected diameter.
- No nodes reached the silhouette guard as their first failure.
- The 32-step orbit remained full density with zero membership churn.

Interpretation: the normal threshold now admits the entire depth-8 level and 81 nodes at depth 7. The next gate for every admitted node is projected diameter. Measured maxima from the previous run were 40.013 px at depth 7 and 31.098 px at depth 8. A projected target of **41 px** should clear projected diameter for these nodes, exposing the silhouette guard (or collapse) without changing depth or normal thresholds. This remains a diagnostic setting, not a production recommendation.

Next focused run (no full test suite, one fixture, selector-only):

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 41 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975
```

Only proceed to image comparison if this run reports accepted collapses.

## Sphere — first effective collapse: depth 301, normal cosine 0.975, projected target 41 px

User-reported Windows selector-only release run:

- Parameters: Sphere; target projected support 41 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard unchanged.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.419 ms.
- All four views produced cluster collapses:
  - Front: 133 collapsed clusters; 2,015 outputs (60.23% reduction).
  - Three-quarter: 121 collapsed clusters; 2,047 outputs (59.60% reduction).
  - Grazing: 132 collapsed clusters; 1,994 outputs (60.65% reduction).
  - Rotated: 125 collapsed clusters; 2,026 outputs (60.02% reduction).
- Aggregate: 20,268 visible fixed-density samples versus 8,082 adaptive outputs, for **60.12% selected-count reduction**.
- First-failure diagnostics show the silhouette guard rejects additional nodes at depths 7 and 8. No nodes were culled.
- Selector query time: 11.762 ms fixed versus 12.023 ms adaptive. Adaptive selection is slightly slower in this measurement, before the 5.419 ms hierarchy build.
- 32-step orbit: selected count ranged from 1,882 to 2,114; maximum adjacent count change 232; maximum Jaccard membership churn **49.37%**.
- This was a selector-only run: no image comparison was performed.

Interpretation: this is the first Sphere result with substantial adaptive count reduction, but it is not yet a successful optimization. The selector query itself is slightly slower, hierarchy construction is extra, and membership churn is high. The next qualification must render the adaptive output and compare it against fixed density using the exact same parameters. Do not start tuning the silhouette guard or adding hysteresis until image fidelity and temporal appearance are measured.

Focused next run (the benchmark's existing test suite can be skipped because this is the same already-built code):

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 41 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

Review all eight image comparisons (four camera views × two lights), especially mask recall/precision, contour p95, alpha coverage error, and shared-pixel RGB error. If quality is unacceptable, reject this operating point rather than interpreting the count reduction as a win. Keep the default settings and production renderer unchanged.


### Sphere — first effective collapse: depth 301, normal cosine 0.975, projected target 41 px

User-reported Windows selector-only release run:

- Parameters: Sphere; target projected support 41 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard unchanged.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.419 ms.
- All four views produced cluster collapses:
  - Front: 133 collapsed clusters; 2,015 outputs (60.23% reduction).
  - Three-quarter: 121 collapsed clusters; 2,047 outputs (59.60% reduction).
  - Grazing: 132 collapsed clusters; 1,994 outputs (60.65% reduction).
  - Rotated: 125 collapsed clusters; 2,026 outputs (60.02% reduction).
- Aggregate: 20,268 visible fixed-density samples versus 8,082 adaptive outputs, for **60.12% selected-count reduction**.
- First-failure diagnostics show the silhouette guard rejects additional nodes at depths 7 and 8. At depth 7, 47 nodes fail normal-cone coherence and 25–33 fail silhouette protection depending on view; at depth 8, 65–85 nodes are accepted and 74–79 fail silhouette protection. No nodes were culled.
- Selector query time: **11.762 ms fixed vs. 12.023 ms adaptive**. Adaptive selection is slightly slower in this measurement, before the 5.419 ms hierarchy build.
- The 32-step orbit selected 1,882–2,114 surfels; maximum adjacent count delta was **232**, and maximum Jaccard membership churn was **49.37%**.
- This was selector-only: no rasterization or image-error comparison was included.

Interpretation: the relaxed 41 px projected-size target exposes substantial collapse, but the selected-count reduction is not yet an optimization result. Selector query time is slightly worse, hierarchy construction is additional, and membership churn is high. The silhouette guard remains active and rejects many otherwise eligible nodes; do not weaken it or add hysteresis before measuring rendered fidelity and temporal appearance.

Next qualification must use the exact same parameters with CPU render comparison:

\x60\x60\x60powershell
.\\scripts\\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 41 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
\x60\x60\x60

Review all eight comparisons (four camera views × two lights), especially mask recall/precision, contour p95, alpha coverage error, and shared-pixel RGB error. Keep production defaults and the renderer unchanged.


### Sphere — image comparison rejects 60% collapse operating point

User-reported Windows CPU render-comparison run:

- Parameters: Sphere; target projected diameter 41 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 13.880 ms.
- Aggregate selected-count reduction remained **60.12%**: 8,082 adaptive outputs from 20,268 visible source samples across four views.
- All eight CPU comparisons failed coverage fidelity:
  - Front: IoU/recall **0.641772/0.642639**, precision 0.997904, contour p95 20.616 px.
  - Three-quarter: IoU/recall **0.642864**, precision 1.000000, contour p95 42.802 px.
  - Grazing: IoU/recall **0.653898**, precision 1.000000, contour p95 42.953 px.
  - Rotated: IoU/recall **0.645873**, precision 1.000000, contour p95 43.829 px.
  - Maximum alpha/coverage byte error was 255; maximum shared-pixel RGB error was 2. Mean byte error was approximately 0.64.
- Candidate coverage was only 7,156–7,306 pixels versus 11,112–11,173 fixed-reference pixels. High precision with low recall indicates that the adaptive proxies omit much of the reference surface rather than substantially over-covering it.
- The 32-step orbit still reached 49.37% maximum Jaccard churn and 232 maximum adjacent selected-count delta.
- The render-comparison invocation measured 15.146 ms fixed query versus 9.443 ms adaptive query; this is selector-only timing and does not include hierarchy construction or rendering. A previous selector-only run measured 11.762/12.023 ms, showing that these small query timings vary. Neither result overrides the clear image-quality failure.

Interpretation: reject the 41 px operating point. Four quadrant proxies under-represent curved Sphere patches at this collapse depth. The selected-count reduction is not acceptable with recall near 0.64 and contour displacement above 20 px in every view. Do not weaken the silhouette guard or introduce temporal hysteresis to compensate.

Next isolate a more conservative projected-size threshold while keeping depth span and normal coherence unchanged. A 32 px threshold is just above the previously measured maximum leaf-level projected support diameter (31.098 px) but below the depth-7 maximum (40.013 px), so it should favor leaf collapses while limiting coarser collapses:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 32 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

This is a diagnostic operating point only. Compare image recall and contour p95 first; do not treat a lower selected count as progress unless coverage improves materially.


### Sphere — 32 px threshold leaves the selected set unchanged

User-reported Windows CPU render-comparison run:

- Parameters: Sphere; target projected diameter 32 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.879 ms.
- The selector produced the **exact same per-view output counts, collapse counts, and represented source counts** as the 41 px run: 2,015 / 2,047 / 1,994 / 2,026 outputs, with 133 / 121 / 132 / 125 collapsed clusters.
- All eight image-comparison records were numerically identical to the 41 px run:
  - IoU: 0.641772–0.653898.
  - Reference recall: 0.642639–0.653898.
  - Candidate precision: 0.997904–1.000000.
  - Contour p95: 20.616–43.829 px.
  - Maximum alpha/coverage byte error: 255; maximum shared-pixel shading byte error: 2.
- Aggregate selected-count reduction remained **60.12%**. Orbit membership churn and count deltas were also unchanged (49.37% maximum Jaccard churn; 232 maximum adjacent count delta).
- Fixed/adaptive query totals were 10.944 / 10.966 ms, effectively equal and excluding hierarchy build and rendering.

Interpretation: lowering the projected-diameter threshold from 41 to 32 px did not change which clusters were accepted. The gate was not limiting the accepted set at 32 px: all clusters that passed normal-cone and silhouette checks also passed the smaller size threshold. The 41/32 px quality failure therefore is not resolved by this modest threshold reduction.

Next use a selector-only diagnostic at **24 px** to establish whether the projected-size gate can reduce the accepted set at all. Do not render-compare unless selected counts or collapse counts actually change:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 24 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975
```

If 24 px still yields the same set, stop threshold tuning: the remaining quality defect is intrinsic to the four-quadrant proxy representation at the currently admitted clusters, and the next development step should change proxy coverage/representation rather than loosen the other rejection gates.


### Sphere — 24 px threshold changes selection and reduces orbit churn

User-reported Windows selector-only release run:

- Parameters: Sphere; target projected diameter 24 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.449 ms.
- All views now select different sets from the 32 px / 41 px runs:
  - Front: 3,110 outputs; 124 collapsed clusters; 38.62% reduction.
  - Three-quarter: 3,064 outputs; 127 collapsed clusters; 39.53% reduction.
  - Grazing: 3,083 outputs; 126 collapsed clusters; 39.16% reduction.
  - Rotated: 2,940 outputs; 135 collapsed clusters; 41.98% reduction.
- Aggregate: 12,197 adaptive outputs versus 20,268 visible fixed-density samples, a **39.82% selected-count reduction**.
- The projected-size gate is now active:
  - At depth 7, all 81 nodes that passed normal-cone coherence fail projected diameter; 47 other nodes fail normal-cone coherence.
  - At depth 8, 70 nodes fail projected diameter in each view; 51–62 fail silhouette protection; 124–135 are accepted.
  - No nodes were culled; depth-span, source-count, material, and invalid-normal failures remain zero.
- Orbit: maximum adjacent selected-count delta **204**; maximum Jaccard membership churn **31.31%**, improved from 49.37% at 41/32 px.
- Aggregate selector query time was 10.522 ms fixed versus 10.902 ms adaptive; adaptive query was about 3.6% slower, and hierarchy build adds another 5.449 ms. This remains a selector-only diagnostic, not an end-to-end performance result.
- No image comparison was run.

Interpretation: unlike 32 px, the 24 px threshold changes the accepted set, prevents depth-7 collapses, reduces the aggregate count reduction to about 40%, and lowers orbit membership churn. The selector timing is still slightly slower than fixed selection, and hierarchy construction is additional. This operating point is not qualified until image coverage and contour fidelity are measured.

Next run the CPU render comparison at these exact parameters. This is the first threshold change that materially alters selection since 41 px, so image comparison is necessary:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 24 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

Evaluate all eight images for reference recall, candidate precision, contour p95, alpha coverage, and shared-pixel shading error. Keep production settings and renderers unchanged.


### Sphere — 24 px render comparison materially improves coverage, but remains unqualified

User-reported Windows CPU render-comparison run:

- Parameters: Sphere; target projected diameter 24 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.354 ms.
- Selected outputs and aggregate reduction matched the selector-only run: 3,110 / 3,064 / 3,083 / 2,940 outputs; 12,197 adaptive outputs versus 20,268 visible source samples (**39.82% reduction**).
- All eight image comparisons show a large improvement over the 32/41 px operating point:
  - Front: IoU/recall 0.921334/0.922246; precision 0.998928; contour p95 23.345 px.
  - Three-quarter: IoU/recall 0.925002; precision 1.000000; contour p95 41.773 px.
  - Grazing: IoU/recall 0.930815; precision 1.000000; contour p95 43.829 px.
  - Rotated: IoU/recall 0.916286; precision 1.000000; contour p95 40.361 px.
  - Reference coverage was 11,112–11,173 pixels; candidate coverage was 10,223–10,400 pixels.
  - Maximum alpha/coverage byte error remained 255; maximum shared-pixel shading byte error was 2. Mean byte error was 0.130–0.156.
- Orbit membership churn remained at 31.31% maximum Jaccard churn; maximum adjacent count delta was 204.
- Aggregate fixed/adaptive selector query time was 8.243 / 10.425 ms (adaptive about 26.5% slower in this run), excluding the 5.354 ms hierarchy build and rendering.

Interpretation: 24 px is a substantial fidelity improvement over 32/41 px: reference recall rose from roughly 64% to 92–93%, while precision stayed near 100%. However, contour p95 remains 23–44 px in all four views, so localized coverage gaps remain severe. The selector is also slower in this measurement before hierarchy construction. This operating point is not qualified as an optimization and must not be connected to production rendering.

Next isolate a stricter **20 px** projected-diameter threshold with the same depth, normal, and silhouette settings. First run selector-only; compare accepted/collapsed node counts and output counts to 24 px. Only run the eight-image comparison if the selected set changes:

```powershell
.\scripts\benchmark-phase12-visibility.ps1 -SkipTests -Fixture "Sphere" -TargetPixels 20 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975
```

The goal is to determine whether fewer leaf collapses materially reduce contour error while preserving useful count reduction. Do not relax the silhouette guard or add temporal hysteresis.


### Sphere — 20 px threshold approaches fixed density

User-reported Windows selector-only release run:

- Parameters: Sphere; target projected diameter 20 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.350 ms.
- Per-view adaptive output was 4,972 / 4,956 / 4,972 / 4,972, with only 6 / 7 / 6 / 6 collapsed clusters.
- Aggregate output was 19,872 versus 20,268 visible fixed-density samples: **1.95% selected-count reduction**.
- Collapse was limited to six or seven accepted depth-8 nodes per view. At depth 8, 246 nodes failed projected diameter; only 3–4 failed silhouette and 6–7 were accepted. Depth-7 nodes continued to fail projected diameter after passing normal coherence.
- Orbit stability improved substantially: maximum adjacent count delta 47 and maximum Jaccard membership churn **2.03%**.
- Aggregate fixed/adaptive selector query time was 10.075 / 7.564 ms, but the output is effectively full density and hierarchy construction adds 5.350 ms.
- No image comparison was run. With less than 2% sample reduction, this operating point is not a useful optimization target.

Interpretation: the threshold sweep now establishes three distinct regimes:
- 41/32 px: about 60% reduction, but only about 64% image recall and severe contour error.
- 24 px: about 40% reduction and 92–93% recall, but contour p95 remains 23–44 px and selector query is slower in the measured run.
- 20 px: nearly full density (1.95% reduction), with low membership churn.

Further threshold-only tuning is unlikely to resolve the tradeoff. The next experiment changes proxy construction while keeping the 24 px acceptance gates fixed.

### Prototype — eight source-preserving representatives per accepted cluster

Code update committed for Windows validation:

- Accepted clusters now emit up to eight representatives, using deterministic 4-by-2 quantile bins along the longer projected axis.
- Each bin chooses the actual source surfel nearest its projected centroid. Position, normal, radius, and material therefore remain values from a real source sample; the previous four-proxy implementation averaged subgroup positions and normals, which could place representatives inside curved surfaces.
- The support sphere remains separate and is used only for culling and cluster acceptance; it is not used as a rendered proxy radius.
- Collapse now requires at least nine source surfels, ensuring that an eight-representative result actually reduces source count. The eight-source boundary has a focused unit test.
- The planar representative test now expects eight distinct source surfels and verifies that each output is copied from the input set.
- This is an experimental representation change, not a production integration. No Windows build/test or image comparison has yet validated it.

Next Windows qualification (run the full Rust test suite, then the focused eight-view CPU image comparison at the 24 px operating point):

```powershell
git pull --ff-only
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 24 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

Compare image recall and contour p95 against the prior four-proxy 24 px baseline (recall 0.916–0.931; contour p95 23.3–43.8 px), as well as selected counts and selector/build timing. Reject the new representation if it does not improve the quality/utility tradeoff. Keep production renderers and defaults unchanged.


### Eight-proxy validation — diagnostics fixture corrected after first test run

User-reported Windows test run after the eight-proxy change:

- cargo test --all-targets stopped in the geometry-benchmark test binary: 124 passed, 1 failed.
- Failure: geometry::visibility::tests::rejection_diagnostics_count_first_failure_at_each_visited_depth, at the expected material_mismatch first-failure assertion.
- Cause: this diagnostic unit test still used eight mixed-material surfels. The new selector correctly rejects clusters with fewer than nine sources before checking material uniformity, so TooFewSources became the first rejection and the test no longer reached its intended gate.
- Corrective change: increase the diagnostic fixture to 12 mixed-material surfels and set leaf capacity to 12. This preserves a single root node above the nine-source minimum, so mixed material remains the first failing gate. No selector behavior or production code was changed.
- Fix committed as e487d90b4d6d9bde1aaa16bb7726067a4294ce34.
- The full test suite and Sphere render comparison have NOT yet completed with this correction. Re-run the same full validation command before drawing conclusions about the eight-proxy representation.


### Sphere — eight source-preserving proxies pass tests and improve image coverage

User-reported Windows validation of the eight-proxy implementation:

- Full `cargo test --all-targets` completed successfully across all binaries:
  - geometry benchmark: 125 passed, 0 failed.
  - application: 104 passed, 0 failed.
  - general benchmark: 53 passed, 0 failed.
  - Phase 12 visibility benchmark: 81 passed, 0 failed.
  - Total: **363 passed, 0 failed**.
- Sphere CPU render comparison at target diameter 24 px, depth span 301, normal cosine 0.975, default silhouette guard:
  - Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.321 ms.
  - Per-view outputs: 3,606 / 3,572 / 3,587 / 3,480.
  - Aggregate output: 14,245 versus 20,268 visible fixed-density samples, or **29.72% reduction**.
  - Collapsed clusters: 124 / 127 / 126 / 135 across the four views.
- Image fidelity improved over the prior four-representative result at the same gates:
  - Front: recall/IoU 0.970302; precision 1.000000; contour p95 23.000 px.
  - Three-quarter: recall/IoU 0.979277; precision 1.000000; contour p95 37.736 px.
  - Grazing: recall/IoU 0.980936; precision 1.000000; contour p95 42.544 px.
  - Rotated: recall/IoU 0.981088; precision 1.000000; contour p95 39.319 px.
  - Candidate coverage: 10,782–10,960 pixels versus 11,112–11,173 reference pixels.
  - Maximum shared-pixel shading error: 2 bytes; mean byte error: 0.0358–0.0557. Maximum alpha error remains 255 because a small amount of reference coverage is still absent.
- Aggregate fixed/adaptive selector query time: 8.658 / 7.486 ms (adaptive about 13.5% faster in this run). This excludes 5.321 ms hierarchy construction and renderer work.
- Orbit: maximum adjacent count delta 152; maximum Jaccard membership churn 24.89%. This remains a selector-membership diagnostic, not a perceptual popping measurement.

Interpretation: source-preserving representatives materially improve coverage compared with averaged subgroup proxies. Recall is now 97.0–98.1% and selector query time was faster in this run, with a 29.72% sample reduction. However, contour p95 remains 23–43 px, hierarchy construction adds cost, and no native WGPU or end-to-end result exists. The eight-proxy representation is promising but not qualified for production.

Next preserve the same selection gates and test a denser **sixteen source-preserving proxy** representation (4-by-4 screen-space quantile bins). This should test whether the remaining contour gaps are caused by insufficient representative coverage, at the expected cost of lower reduction. Run the full test suite and the same Sphere eight-image comparison. Do not integrate into production even if the CPU result improves.


### Prototype — sixteen source-preserving representatives per accepted cluster

Code update committed for Windows validation:

- Increased the deterministic projected quantile partition from 4-by-2 to **4-by-4**, producing up to sixteen actual source-surfel representatives per accepted cluster.
- Raised the minimum source count for collapse from nine to seventeen, ensuring a sixteen-surfel output is a strict reduction.
- Updated the planar test to use 20 source surfels and assert sixteen distinct outputs, each copied exactly from the source set.
- Updated the no-collapse boundary test to retain all sixteen sources and the mixed-material diagnostics fixture to use twenty sources so its intended first-failure gate remains testable.
- Selection gates, support-sphere logic, representative source properties, production renderer, and default settings are otherwise unchanged.
- Code commit: `409791e37a57c27618088bfc8c34d7ad2e743c6e`.
- No Windows build/test or image comparison has yet validated this sixteen-proxy prototype.

Next qualification uses the same Sphere fixture and 24 px / 301 depth-span / 0.975 normal-cosine settings as the eight-proxy baseline. Run the full suite and all eight CPU image comparisons:

```powershell
git pull --ff-only
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 24 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

Compare recall, contour p95, selected output count, selector query time, and hierarchy build time against the eight-proxy baseline: 29.72% selected-count reduction, 97.0–98.1% recall, 23.0–42.5 px contour p95, 7.486 ms adaptive query total, and 5.321 ms hierarchy build. Do not promote based on coverage alone; 16 proxies are expected to reduce the savings further.


### Sphere — sixteen source-preserving proxies nearly restore reference coverage

User-reported Windows CPU render-comparison run:

- Phase 12 visibility benchmark test binary: 81 passed, 0 failed. Release benchmark compiled and completed.
- Parameters: Sphere; target diameter 24 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.995 ms.
- Per-view output: 4,598 / 4,588 / 4,595 / 4,560; aggregate output 18,341 versus 20,268 visible fixed-density samples, a **9.51% reduction**.
- All eight image comparisons are close to the fixed-density reference:
  - Front: recall/IoU 0.998200; precision 1.0; contour p95 6.325 px.
  - Three-quarter: recall/IoU 0.999103; precision 1.0; contour p95 12.806 px.
  - Grazing: recall/IoU 0.999105; precision 1.0; contour p95 7.000 px.
  - Rotated: recall/IoU 0.999283; precision 1.0; contour p95 7.071 px.
  - Candidate coverage: 11,092–11,163 pixels versus 11,112–11,173 reference pixels.
  - Maximum shared-pixel shading error: 1–2 bytes; mean byte error: 0.00149–0.00350.
  - Maximum alpha error remains 255 because a small number of reference pixels are still absent; the aggregate coverage metrics show the misses are rare.
- Aggregate fixed/adaptive selector query time: 11.172 / 11.497 ms. Adaptive query was about 2.9% slower, before the 5.995 ms hierarchy build and renderer costs.
- Orbit: maximum adjacent count delta 48; maximum membership Jaccard churn **11.31%**.

Interpretation: sixteen source-preserving proxies achieve near-reference image coverage and reduce orbit membership churn, but retain only 9.51% fewer samples. Query time is slightly slower than fixed selection and hierarchy construction is additional. This is a quality-oriented fallback, not a demonstrated optimization.

The eight- and sixteen-proxy results bracket a useful quality/reduction tradeoff. Next test **twelve source-preserving proxies** using a 4-by-3 quantile partition, retaining the same 24 px selection gates. The expected sample reduction should lie between the eight- and sixteen-proxy results. This experiment will determine whether a useful middle point exists without changing acceptance gates or source-preserving selection.



### Prototype — twelve source-preserving representatives per accepted cluster

Code update committed for Windows validation:

- Changed the projected quantile layout to **4-by-3**, producing up to twelve distinct source-surfel representatives per accepted cluster.
- Raised the minimum source count for collapse to thirteen, so an accepted cluster always emits fewer surfels than it contains.
- Updated the planar representative test to assert twelve distinct source surfels from a 20-sample input.
- Updated the no-collapse boundary test to retain all twelve sources and the mixed-material diagnostics fixture to use sixteen sources, remaining above the new minimum.
- Selection gates, support envelope, source-sample selection rule, and production renderer are unchanged.
- Code commit: `fb353b1f9f490a7f666c5104d418b0e94ff60345`.
- No Windows test or render comparison has yet validated the twelve-proxy prototype.

Next run the complete test suite and the same eight-view Sphere comparison used for the eight- and sixteen-proxy results:

```powershell
git pull --ff-only
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Sphere" -TargetPixels 24 -MaximumDepthSpan 301 -MinimumNormalCosine 0.975 -RenderComparison
```

Compare all eight images, selected-count reduction, query/build times, and orbit churn. The target is a middle ground between the eight-proxy result (29.72% reduction but 23–43 px contour p95) and the sixteen-proxy result (9.51% reduction and 6–13 px contour p95). Do not promote without a measured quality and end-to-end performance benefit.


### Sphere — twelve source-preserving proxies complete the middle-point comparison

User-reported Windows Phase 12 validation:

- Phase 12 visibility benchmark tests: **81 passed, 0 failed**; release benchmark compiled and completed.
- Parameters: Sphere; target diameter 24 px; maximum depth span 301; minimum normal cosine 0.975; default silhouette guard.
- Source: 5,067 surfels; 511 hierarchy nodes; hierarchy build 5.387 ms.
- Per-view outputs: 4,102 / 4,080 / 4,091 / 4,020; aggregate output 16,293 versus 20,268 visible fixed-density samples (**19.61% reduction**).
- All eight image comparisons:
  - Front: recall/IoU 0.990821; precision 1.0; contour p95 23.345 px.
  - Three-quarter: recall/IoU 0.995425; precision 1.0; contour p95 32.527 px.
  - Grazing: recall/IoU 0.996330; precision 1.0; contour p95 18.682 px.
  - Rotated: recall/IoU 0.996863; precision 1.0; contour p95 22.023 px.
  - Candidate coverage: 11,010–11,132 pixels versus 11,112–11,173 reference pixels.
  - Maximum shared-pixel shading error: 2 bytes; mean byte error: 0.0062–0.0173.
- Aggregate fixed/adaptive selector query time: 8.640 / 10.554 ms. Adaptive query was about 22.2% slower in this run, before the 5.387 ms hierarchy build and renderer costs.
- Orbit: maximum adjacent count delta 100; maximum Jaccard membership churn 22.80%.

Interpretation: twelve proxies are a genuine middle point between eight and sixteen proxies: 19.61% selected-count reduction, 99.08–99.69% recall, and contour p95 18.7–32.5 px. The quality is better than the eight-proxy result but below the sixteen-proxy result. Selector query time was slower than fixed selection, and hierarchy build remains additional. No more proxy-count experiments are planned; retain the twelve-proxy implementation as the current experimental representation and shift work to runtime data lifecycle and integration infrastructure.

### Dynamic geometry support — hierarchy refit

Added `SurfelClusterTree::refit` for fixed-topology geometry updates:

- Accepts an updated source-surfels slice with the same source count.
- Validates the entire incoming snapshot before mutation; invalid input leaves the current tree untouched.
- Replaces source positions, normals, radii, and material IDs, then recomputes each node's representative, support radius, normal cone, material-uniformity flag, source-order key, and position bounds.
- Preserves the existing source partition and node topology without re-sorting or allocating a new tree.
- Returns an explicit source-count mismatch error when topology/sample count changes.
- Documents the intended boundary: refit is for coherent deformation and fixed-topology updates; large deformations or changed sampling should trigger a full rebuild because the original spatial partition may no longer be representative.
- Added tests comparing refit selection with a fresh tree after coherent translation/normal/radius/material updates, plus tests for count mismatch and invalid-input atomicity.
- Implementation commit: `943fe6c80e7abba5eed071c9d72c10724871358a`.
- Refit tests commit: `939d17bcb375979a073a82dc65de6f2787f5882f`.
- Windows compilation and tests for the refit API are pending; no claim of passing validation yet.

Next development should exercise refit as a geometry lifecycle operation and connect it to scene/cache revision handling. Keep the production renderer path unchanged. No further proxy-count sweep is scheduled.


### Scene lifecycle integration — lazy visibility-tree cache

Connected the refit API to ProceduralScene:

- Added cached_visibility_tree(sampler, bounds, build_config), which exposes a hierarchy only when all per-object sampled caches are current.
- Reuses the existing tree when source data is unchanged.
- When only transform paths change and the flattened sample count stays stable, refits the existing hierarchy with the updated world-space surfels.
- Rebuilds when field revisions, sampler configuration, bounds, geometry/node counts, build configuration, or total source count changes. This avoids carrying an old partition across a field edit or sampling/topology change.
- Returns no tree while scene sampling caches are stale or when the scene has no surfels.
- Added a scene-level test covering cache reuse, transform invalidation/refit, updated source data, and field-revision invalidation/rebuild.
- Code commits:
  - f2d28237145256f73c765de17dbe6c58e88b88b5 — scene visibility cache.
  - 32ae303c480dcf0ba4158af25037e0b9fb3c56f0 — scene lifecycle test.
  - 67fd866800e3385edf93df060c4e0aed026343a2 and a3d5930a1f9f28bd49a02242847bb0219485ad45 — test borrow/import corrections.
- The environment used for this change has no Rust toolchain, so these new refit/scene-cache changes are not locally compiled. Windows validation is still required; do not treat the code as test-passed until that run completes.

Next development: consume the scene-cached visibility tree from an explicit experimental runtime path, then carry selected surfels through the renderer update/upload contract. Keep current render modes and default fixed-density behavior unchanged.


Scene-cache follow-up hardening:

- Added per-node structure revisions for child insertion/removal and geometry removal.
- The scene visibility-cache key now includes the ordered structure signature, so replacing a child with another child while keeping object/node counts unchanged still forces a rebuild instead of reusing the old partition.
- Commit: d9857ebc83e61f62a81d5a69d20b4ebfda3d5b95.
- This follow-up is also pending Windows compilation and test validation.


## Scene visibility cache steady-state update

The scene-level visibility cache now checks its field, sampler, bounds, topology, and transform signatures before flattening geometry. An unchanged scene returns the existing hierarchy directly instead of allocating and copying a combined surfel vector on every visibility query. Transform-only changes still flatten the refreshed geometry once and refit the existing fixed partition when the source count is unchanged; field/topology/configuration changes rebuild it. Regression assertions verify stable hierarchy allocation across transform refits and a new hierarchy after field revision. This change is committed but awaits Windows test validation. It does not connect adaptive selection to a renderer or alter production behavior.


## Experimental adaptive CPU renderer — first runtime connection

Added an explicitly selected CPU runtime for the Phase 12 visibility hierarchy:

- Launch with `renderer=surfel-adaptive-cpu`. Example: `cargo run --release -- renderer=surfel-adaptive-cpu surfel-demo`.
- The first live Field Demo revealed visible holes at the benchmark's 24 px cluster threshold. The runtime now uses a coverage-first 4 px target projected diameter, with the same 0.975 normal cosine, 301 world-unit maximum depth span, and unchanged silhouette guard. The 24 px value remains only the Sphere benchmark operating point; the new 4 px runtime setting is conservative and awaits a fresh Field Demo comparison.
- The Field Demo now passes its `ProceduralScene`, sampler configuration, and bounds into the adaptive renderer. The renderer queries `ProceduralScene::cached_visibility_tree` directly; unchanged-frame queries reuse the scene-owned hierarchy without flattening/copying the source surfels. Transform-only updates follow the scene cache's refit path.
- Other flat fixture/asset inputs still use the renderer-owned hierarchy until their builders expose procedural scene graphs.
- Selection evaluates view-dependent visibility against the live object rotation, camera rotation/position, projection scale, near plane, and current viewport on every frame.
- Selected source representatives are converted back to render surfels and replace the CPU renderer's active set each frame. The fixed-density `surfel-cpu` renderer and native `surfel-gpu` renderer are unchanged and remain separate modes; the application default is unchanged.
- Exact RGBA colors are assigned stable material IDs before hierarchy construction. Mixed-color clusters therefore cannot collapse into one representative, preserving material and alpha boundaries.
- Invalid source surfels are filtered using the oriented renderer's validity constraints. Invalid projection/view or hierarchy-selection failure falls back to the full valid source set rather than hiding geometry.
- Added focused selector tests for a uniform planar patch collapsing to twelve source representatives, mixed-color preservation, and fail-open projection handling. Renderer-mode tests cover the new explicit name and confirm that it is CPU-only and uses oriented surfels.
- The runtime reports source/output counts, hierarchy node count, collapsed clusters, and culled clusters once after each scene load.

This connects the Field Demo to the scene-owned visibility lifecycle, but it is not a production promotion. Selection and rasterization still run on the CPU every frame. The measured Sphere selector timings do not establish an end-to-end speedup, and the Field Demo's 4 px coverage-first setting still needs a fresh Windows image review.

Windows validation is pending for this integration. Run:

```powershell
git pull --ff-only
cargo test --all-targets
cargo build --release
cargo run --release -- renderer=surfel-adaptive-cpu surfel-demo
```

Confirm the adaptive startup line reports a nonzero hierarchy-node count and inspect the orbit for missing patches, silhouette loss, or visible popping. Keep `renderer=surfel-adaptive-cpu` opt-in until those checks are complete.


## Adaptive runtime consumes the scene-owned hierarchy

The Field Demo no longer builds a standalone sample vector for the adaptive renderer:

- `SurfelDemoScene` retains the `ProceduralScene`, the exact `SamplerConfig`, and its sampling bounds alongside the sampling metrics.
- The demo builder samples through `ProceduralScene::rebuild_surfels` and obtains its metrics from the validated per-node scene cache.
- The renderer contract now accepts a procedural scene. `AdaptiveSurfelRenderer` stores the scene and sampler, primes `cached_visibility_tree` once at load, and queries that cache for subsequent frame selections.
- The existing steady-state signature check therefore avoids flattening/copying the 164k-source Field Demo on each frame. Transform-only edits use the existing cached-tree refit path; field/sampler/bounds/topology changes invalidate the tree according to the scene cache.
- The runtime keeps a fixed-density fallback snapshot for invalid projection or cache/selection failure. Other fixture inputs continue to use the renderer-owned selector path for now.
- Added a focused runtime test that selects through the scene-owned tree, checks source/material preservation, and exercises a transform-only cache refit.

These changes are committed but have not yet been compiled or tested on Windows. The successful earlier `cargo build --release` only validates the previous renderer-owned path; it does not validate this new renderer trait handoff or the scene-backed demo builder.


## Follow-up Windows compile correction

The latest Windows run compiled and launched the release adaptive renderer. At the 4 px coverage-first threshold it rendered all 163,988 input surfels with zero collapsed or culled clusters; the displayed image is therefore a full-density quality baseline, not evidence of adaptive sample reduction.

The all-target test build exposed two E0502 borrow errors in the scene-cache regression test. The test retained a mutable borrow of the cached tree while reading the scene's build revision. The assertions now extract the tree pointer, input count, and owned selection result inside a limited borrow scope, then inspect the scene revision after the borrow ends. The refit/rebuild checks remain intact.

Fix commit: `026fbcf323cac19cc579daf3c616e59abed123c6`.

The all-target suite has not yet been rerun after this correction.

## Scene-cache regression — transform-dependent sample counts

Follow-up to the Windows run where the renderer launched but the scene-cache test remained the only reported failure:

- The regression assumed a transform-only edit always preserves the sampled surfel count and therefore always refits the existing tree.
- That assumption is not guaranteed: the adaptive sampler traverses a fixed, grid-aligned octree, so moving a field can change which leaf cells emit surfels.
- The test now checks the actual lifecycle contract: stable source count must refit without incrementing the build revision; changed source count must rebuild and increment it.
- The subsequent field-revision change must increment the build revision once more, regardless of which transform path occurred.
- Fixed-density selection and exact material preservation assertions remain in place.

Correction commit: `cc5773e8baedc0c649aa236be32639915a30a8f3`.

This revision has not yet been run on Windows. The renderer has launched successfully at full source density (163,988 in / 163,988 out); the remaining task is to confirm this scene-cache test and the full suite are green.


## Adaptive runtime test — transformed hierarchy topology

The next Windows test run isolated one remaining assertion in `procedural_runtime_consumes_the_scene_owned_visibility_cache`:

- Before and after the test translation, the hierarchy node count differed (728 versus 721).
- This is consistent with the sampler's grid-aligned adaptive subdivision producing a different source-sample count after translation. The runtime test incorrectly required identical hierarchy node counts unconditionally.
- The assertion now checks the moved scene's actual cached surfel count, requires a valid rebuilt/reused hierarchy, and requires the selected geometry to reflect the transformed positions rather than the original fallback snapshot.
- It requires node count stability only when the transformed source count is itself unchanged.

Correction commit: `41e9f2e438227474e7ce570a0b36628c5ee1c518`.

This correction needs a Windows rerun. The reported release launch remains successful, and the separate scene-cache test correction is retained.


## Adaptive CPU frame-update allocation reuse

The live adaptive CPU renderer replaces its selected surfel set on every frame. The CPU surfel renderer previously rebuilt its prepared-surfel vector with `collect()` on every replacement, allocating a fresh backing buffer and discarding the previous one.

- Replaced that path with in-place clear/extend, retaining the prepared-surfel vector's capacity across frames.
- Transparency state is recomputed from the replacement set rather than accumulated from prior frames, preserving the existing opaque/translucent transition behavior.
- Added a focused test verifying capacity retention and correct transparency-state reset.

Implementation commits: `ded60fb5218bbc780fe798030008f2a8cea70044`, `1675bbc0ca60c54e91175f5f712f44bde429348c`.

The reported 84-test run preceded this storage-reuse change; rerun the relevant Windows test target to validate the new regression test.

## One-shot adaptive selector rejection diagnostics

The experimental adaptive CPU renderer now collects detailed selector diagnostics only on the first rendered frame after a scene load or source replacement. It uses the same selection result that is rendered; it does not perform a second diagnostic-only traversal.

The startup report includes:
- The active projected-diameter, normal-cone, depth-span, and silhouette gates.
- Per-hierarchy-depth visited, accepted, culled, and first-rejection counts.
- Maximum observed projected support diameter and depth span, plus the observed normal-cone cosine range.

Subsequent frames use the standard non-diagnostic selection path, so per-depth diagnostic counters and storage are not added to steady-state frame selection. This should identify which gate prevents useful collapse in the live Field Demo without changing any selection thresholds or image output.

Implementation commit: `4d0c4c9152f7cbc1f996cc7aac9759e060960671`.

A regression in `procedural_runtime_consumes_the_scene_owned_visibility_cache` now exercises the diagnostic selection path and asserts that per-depth rejection data is returned.

Runtime diagnostics commit: `4d0c4c9152f7cbc1f996cc7aac9759e060960671`. Regression coverage commit: `0d626cf4859aac43cfa080164b560bbfca1c2b4b`.

This diagnostics change awaits the next Windows `cargo test --all-targets` and adaptive Field Demo launch. It does not change the fixed-density renderer, adaptive selection settings, or promotion status.

## Windows validation feedback — compile fix and shared-library warning cleanup

The local build log supplied after the diagnostics change came from the revision before the final compile and warning-cleanup commits. It still reported:
- The old three-argument `selector.select` call in `invalid_projection_fails_open_to_fixed_density_input`.
- The removed `SurfelFrameRenderer::surfel_count` accessor.
Those two issues are corrected on the current branch: the test passes `false` for the diagnostics flag, and the unused accessor is absent.

The previous benchmark-only `dead_code` allowances were not the preferred final solution. The application and benchmark had been compiling broad source-module trees independently, which produced a large set of dead-code warnings in the benchmark binary. The module boundary is now a proper library target:
- Added `src/lib.rs` exporting the shared `events`, `geometry`, `graphics`, `helpers`, `renderer_mode`, and `types` modules.
- The application binary imports those modules from the library instead of redeclaring them.
- The benchmark imports `graphics` and `types` from the same library instead of path-including duplicate module trees.
- Removed the benchmark's path-based module declarations and associated broad lint allowances.

This eliminates false-positive dead-code warnings caused by compiling partial copies of application modules as a benchmark binary, while leaving genuinely unused private code visible to the compiler. The user subsequently reported that the Windows all-target test and release build were green with **no warnings** after the benchmark API visibility corrections at commit `9d53526`. That confirms the library-target cleanup. The later proxy-coverage algorithm change remains separately pending Windows validation.


## Windows validation feedback — benchmark API visibility

The Windows build after introducing `src/lib.rs` exposed two API visibility regressions:

- `perfectengine-benchmark` imports the off-screen CPU reference function from the library target, so `render_cpu_frame` must be public rather than `pub(crate)`.
- `geometry-benchmark` still builds its own path-based renderer modules and relies on `SurfelFrameRenderer::surfel_count`. Removing that accessor broke its benchmark helpers and parity tests.

Corrections:
- Exposed `graphics::cpu_renderer::render_cpu_frame` as a documented public off-screen reference function.
- Restored `SurfelFrameRenderer::surfel_count` and made the off-screen renderer type plus its `new` / `render` methods public, matching its documented role as a benchmark and image-quality fixture API.
- Kept the application, benchmark, and production renderer behavior unchanged.

User-reported Windows validation after these API visibility corrections: **all targets green, release build green, no warnings**. This confirms the shared library target and benchmark API boundaries compile cleanly at commit `9d53526`. The subsequent adaptive-selection change documented below is a new unvalidated change and still needs Windows tests.

## Adaptive collapse gate now measures proxy coverage error

Replaced the cluster-wide projected support-diameter acceptance test with an image-space error bound that matches the actual twelve-source-proxy representation.

The former gate rejected a cluster because its *entire support sphere* was wider than a threshold. That measures total patch size, not how much visible source coverage is lost when twelve source surfels represent the patch. It prevented dense but broad patches from collapsing even when the selected source representatives were close to every original source footprint.

The new gate:
- Builds the same deterministic 4-by-3 quantile representatives that will actually be rendered.
- Projects centers through the renderer's exact float-to-pixel conversion (integer truncation/saturation, then pixel-center offset) before binning and measuring error. This avoids underestimating gaps across pixel boundaries.
- Assigns every source surfel to its representative in the same quantile bin. The bound is the distance from each source footprint to that representative's guaranteed center pixel, adding the full source-disk radius when the renderer draws a disk (radius at least 0.75 px). Subpixel sources are single pixel centers. The representative disk's additional coverage is deliberately not credited, making the bound conservative.
- Uses the maximum assigned bound; a different representative can only be closer. Each representative remains an actual source surfel, so the reduced output cannot introduce a disk that was not already in the source geometry.
- Keeps the support sphere for conservative visibility culling. Material uniformity, normal-cone coherence, depth span, silhouette protection, and the thirteen-source minimum remain unchanged.
- Rejects collapse when projected positions, pixel radii, or measured gaps become non-finite; the selector falls back to the original source surfels rather than treating invalid math as zero error.

The setting is now named `maximum_proxy_coverage_error_pixels` / `MaximumProxyCoverageErrorPixels`. The old PowerShell `-TargetPixels` parameter and CLI `--target-pixels` flag remain accepted as naming aliases, but their numeric value now means the maximum uncovered proxy-footprint gap, **not** the old whole-cluster diameter. Startup and benchmark diagnostics now report proxy-coverage error instead of projected patch diameter.

The benchmark's fixed-density baseline now sets `enable_cluster_collapse: false` explicitly, so even coincident source surfels cannot be accidentally collapsed in the reference result.

Regression tests cover:
- A broad, dense planar patch that exceeds the old total support-diameter threshold but has a small proxy coverage error and may safely collapse.
- An isolated source-footprint gap that exceeds the error budget and prevents collapse.
- Explicit fixed-density mode preserving all source surfels even when the same cluster would otherwise qualify for collapse.
- Non-finite proxy-coverage calculations failing open without culling or collapsing source surfels.

**This algorithmic change is committed but not yet Windows-validated.** The next run should be:

```powershell
git pull --ff-only
cargo test --all-targets
cargo build --release
cargo run --release -- renderer=surfel-adaptive-cpu surfel-demo
```

Check the Field Demo's input/output counts, per-depth proxy-coverage errors, and image appearance. A nonzero reduction is not a pass by itself; compare for missing patches, boundary erosion, and orbit popping before treating this as a useful adaptive result.


## Windows feedback — first Field Demo proxy-coverage run

The first run after the proxy-coverage gate reported:
- Field Demo source count: 163,988.
- Adaptive output: 103,533 surfels (36.87% fewer), 2,596 collapsed clusters, and zero culled clusters.
- The image was reported as **splotchy**. This is a quality failure despite the reduction and does not satisfy Phase 12 promotion criteria.
- `cargo test --all-targets` failed because two scene-cache tests still used the renamed `target_projected_diameter_pixels` field. The release build and adaptive demo launch succeeded, but that does not replace the failed test result.

Corrections committed:
- The two scene-cache assertions now set `enable_cluster_collapse: false` explicitly. They verify fixed-density selection rather than relying on an obsolete tiny threshold.
- The live Field Demo maximum proxy-coverage error was reduced from 4 px to 1 px. The 4 px allowance produced visibly patchy output; 1 px is a more conservative validation point. It is not yet a qualified production threshold.

The next Windows run should repeat `cargo test --all-targets`, `cargo build --release`, and the Field Demo. Compare output count and image quality at the new 1 px limit. If the image remains splotchy, do not relax the error gate just to recover reduction; investigate representative placement/coverage and normal/material boundaries instead.


## Windows validation — one-pixel proxy coverage gate

The latest Windows run compiled the branch and completed 115 of 116 library tests successfully. The only failure was `runtime_default_keeps_larger_projected_patches_at_source_density`: its 4-by-4 fixture used one-pixel sample spacing, so a twelve-proxy selection could legitimately meet the inclusive one-pixel maximum coverage-error bound.

The fixture now uses four-pixel spacing, making it a genuinely broad projected patch that should remain at source density under the runtime's one-pixel bound. This changes the test input, not the selector threshold or runtime behavior.

The same run launched the Field Demo successfully, but the one-pixel setting retained all 163,988 source surfels and collapsed no clusters. This is a full-density image baseline only; it does not demonstrate adaptive reduction. The targeted test correction and the complete all-target suite still need a Windows rerun.


## Windows validation — fixture correction confirmed

The user reports the complete `cargo test --all-targets` suite is green after the broad-patch runtime fixture was corrected to use four-pixel sample spacing. The earlier single assertion failure is resolved. The user did not provide a commit SHA with this pass report, so it is recorded as validation of the fixture correction, not as validation of the subsequent selector rewrite.

## Adaptive variable-count source proxies

The fixed 4-by-3 bin representation has been replaced with deterministic farthest-point coverage:

- Seed with the actual source surfel nearest the center of the cluster's projected bounds.
- Repeatedly add the source with the largest remaining footprint gap to its nearest selected proxy.
- Stop as soon as the configured maximum proxy-coverage error is satisfied.
- Allow up to 48 proxies per cluster, but never use as many representatives as source surfels. If the bound is not met before the cap, reject that cluster collapse and traverse its children / retain its sources.
- Keep exact pixel-center projection, source-footprint radii, fail-open handling, and all material, normal-cone, depth-span, silhouette, and support-sphere culling gates.

This removes the fixed twelve-proxy bottleneck. A projected patch that rasterizes to one pixel can now use one source proxy; isolated regions receive additional proxies only where needed. The implementation does not claim the 1 px error bound is a perceptual image-quality proof.

Regression coverage now includes:
- One proxy for a planar source set whose samples all map to one raster pixel.
- More than one proxy for a cluster containing isolated projected regions.
- More than twelve proxies for a dense grid whose raster coverage requires a larger representative set.
- Existing source preservation, conservative gap, material/normal/depth, culling, and fixed-density cases remain.

Implementation commits: `9b50f48` (variable farthest-point proxy selection), `bd247a8` (raster-equivalent subpixel assertion), and `11e1129` (one-row planar fixtures).

**Windows validation is required for these latest selector and test changes.** Re-run `cargo test --all-targets`, `cargo build --release`, and the adaptive Field Demo. Keep the runtime at 1 px for the first comparison; assess both output reduction and image continuity before considering any threshold change.


### Variable-proxy test follow-up

Additional assertions that encoded the retired twelve-proxy output count were updated:
- The refit/rebuild parity test now requires a nonempty reduced set of valid updated source surfels rather than exactly twelve.
- The runtime selector test likewise validates source membership and actual count reduction without prescribing a fixed count.
- The one-pixel planar fixtures were aligned to the same raster row so the one-proxy expectation tests a genuinely one-pixel source footprint.

Follow-up commits: `4dde251` and `eb2031c`. These are part of the same unvalidated variable-proxy change; rerun all targets on Windows after pulling the latest branch.


A final cap-exhaustion regression was added in commit `5c47b2a`: a dense grid requiring more than 48 proxies must not collapse; the selector must retain the full source set and report the remaining coverage error. This completes the intended fail-open behavior at the representative cap. It is included in the pending Windows validation.
