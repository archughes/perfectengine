# Phase 12 — Adaptive Surfel Density and Visibility

**Branch:** phase/12-adaptive-surfel-density-visibility  
**Parent:** Phase 11 renderer stabilization  
**Status:** The maximum-source-radius quadrant proxy passed focused Synthetic Cube image comparison. The first eight-fixture representative batch (80 Phase 12 tests passed) retained all samples across Sphere, Hard Edge Box, Thin Cross, Overlap Lobes, Depth Scale, Closed Cavity Shell, Enclosed Channel, and 100k Large Splats. A subsequent Large Splats run at 24 px / 0.5 depth span again retained all 100k samples, with adaptive query slower than fixed and 301.911 ms hierarchy build. Relaxing depth alone is insufficient. A benchmark-only minimum normal cosine override (default 0.985) has been added to isolate normal coherence; this update is not yet Windows-tested. Native WGPU and end-to-end costs remain pending.

## Goal

Reduce per-frame surfel work when a cluster is outside the view or when multiple small, coherent surfels can be represented by one conservative candidate. Preserve the Phase 11 fixed-density renderer as the image-quality reference and production fallback until the prototype passes target-machine comparison.

## Scope and staged implementation

### 12A — Deterministic hierarchy and conservative visibility (prototype)

- Build a deterministic binary hierarchy over an immutable surfel snapshot using longest-axis median splits.
- Store source ranges, a support sphere enclosing every source surfel disk, a candidate representative, normal-cone metadata, material uniformity, and stable first-source index.
- Cull a node only when its support sphere is wholly outside the projected viewport or wholly behind the renderer's near-depth threshold.
- Fail open on non-finite intermediate projection values; uncertain bounds must retain work.
- Preserve source ordering after traversal so equal-depth ownership and deterministic output remain stable.
- Keep this API independent from the application renderer and default path.

### 12B — Conservative view-dependent cluster reduction

A cluster may collapse to one representative only when all conditions hold:

1. It contains at least two source surfels.
2. All source surfels use the same material ID.
3. Its normal cone is narrow enough to meet the configured cosine threshold.
4. Its maximum support diameter is within the projected pixel threshold.
5. The complete normal cone stays away from the view tangent/silhouette guard band.
6. The view-space depth span of the source-center AABB remains within the configured depth tolerance.

Otherwise descend into children or retain visible source surfels individually. Mixed materials, normal discontinuities, and silhouette-facing clusters are never collapsed by the current selector.

### 12C — Quality and temporal qualification

- Compare visible fixed-density and selected CPU images across the Phase 11 fixture family and four camera orientations × two light placements; later extend the same comparison to native WGPU after CPU image error is understood.
- Track coverage/IoU, precision/recall, contour p95, max byte/shading error, and per-fixture outliers.
- Run image-space camera sweeps that cross cluster screen-size and silhouette thresholds; record frame-to-frame image changes and visible popping. An optional 32-step CPU render sweep now compares signed per-channel frame deltas from fixed-density and adaptive renders, reporting mean/p95/max temporal divergence. Treat it as a diagnostic, not a perceptual pass threshold.
- Add stable transition/hysteresis only if the deterministic selector demonstrates unacceptable threshold flicker; keep hysteresis bounded and test camera reversal.
- Measure hierarchy build/update time, per-view query time, selected count, GPU upload/rebuild cost, GPU stage time, memory, and complete frame time.
- Test at least the GTX 650/Vulkan target. Preserve full-density input as a side-by-side baseline and fallback.

## Live application fixture viewer

The interactive `perfectengine` binary exposes the default Teapot + Cube scene, teapot, cube, the field demo, one canonical entry for each primitive, all Phase 11 geometry/render fixtures, with the transparency scene on the dropdown's first page, and the Phase 7/9/8 synthetic stress profiles through a top-left SDL dropdown. Redundant `Field Object` aliases were removed. Added stress profiles cover a 350k synthetic sphere, a synthetic hard-edged cube, high overlap, large splats, and an 8x duplicate-overlap workload. The FPS badge is always visible by default. This viewer is a development/inspection surface; scene selection does not enable the Phase 12 cluster hierarchy.

## Current prototype behavior

geometry::visibility::SurfelClusterTree implements the deterministic hierarchy, conservative support spheres, viewport/near-plane culling, material and normal-coherence checks, a projected-size threshold, a view-space depth-span gate, silhouette protection, and stable source ordering. Its unit tests cover those decisions and fixed-density fallback behavior.

scripts/benchmark-phase12-visibility.ps1 runs the Rust test suite and a CPU selector benchmark. `-TemporalComparison` / `--temporal-comparison` adds a 32-step image-space camera sweep: at each step it renders fixed-density and adaptive CPU frames, then compares their signed per-channel frame-to-frame changes. It reports mean motion deltas and mean/p95/max temporal divergence. This adds substantial work and should first be run on a focused fixture rather than the full matrix. The legacy `-Shape sphere|rounded-box|capsule` interface remains available; `-Fixture <name>` selects one geometry-backed fixture; `-AllFixtures` runs the expanded Phase 11 and synthetic stress set. Each fixture reports hierarchy construction, source memory, four camera-orientation selections, fixed-density versus adaptive sample counts, cull/collapse statistics, and selector query times. With `-RenderComparison`, the production off-screen CPU oriented-surfel renderer compares fixed-density visible input against adaptive output at the Phase 11 four-camera-by-two-light matrix (eight image comparisons). Metrics include mask IoU, reference recall, candidate precision, contour p95, mean/max byte error, and covered-pixel shading error. Qualification inputs use a separate target-error-controlled builder, defaulting to the Phase 11 0.15 normalized error; live viewer samples remain coarser for responsiveness. Fixture mode also defaults to 0.64 pixels per scaled world unit (equivalent to the Phase 11 64 pixels per original unit); the legacy unit-scale `--shape` benchmark retains its 18 pixels per unit default. Override either with `-ProjectionScale` / `--projection-scale`. A separate 32-step orbit reports adjacent selection-set Jaccard churn and sample-count changes as diagnostics. The optional temporal render sweep shares these camera angles and adds image-space evidence, but neither diagnostic alone establishes unacceptable popping or justifies hysteresis.

The selector is still not connected to either production renderer. The CPU image comparison measures how adaptive output changes the existing CPU oriented-surfel rasterizer relative to the visible fixed-density selection; it is not an analytic ground-truth comparison, a native WGPU result, or an end-to-end frame-time measurement. Orbit Jaccard churn is only a change in selected surfel membership; it is not a perceptual popping score and cannot justify hysteresis by itself. The all-fixture selector benchmark excludes Teapot/Cube asset loading and the transparency renderer-only fixture because alpha is not represented in the current `Surfel` record.

## Error budget and promotion gates

The current selector is experimental, not yet assigned a passing image-error budget. The comparison now reports alpha/coverage error separately from RGB shading error on pixels covered by both renderings, because the renderer stores pixels as [alpha, red, green, blue] and the legacy max-byte metric conflates coverage and shading. Promotion requires all of the following:

- No unexplained missing visible clusters or false culls in adversarial/offscreen/near-plane tests.
- Full-density Phase 11 mode remains bit-for-bit available as a reference.
- On every selected fixture/view, establish a project-approved image-error budget using the Phase 7/8 metric definitions; do not loosen existing thresholds silently. The Synthetic Cube 16-pixel run is a failed quality experiment: the conservative support-sphere disk expanded front-view coverage by about 2.38× and yielded IoU 0.420 / precision 0.420.
- No unacceptable temporal popping during continuous camera movement and reversal.
- Repeatable reduction in selected visible surfels on representative scenes, not only a synthetic planar patch.
- End-to-end frame-time improvement after CPU selection, upload/rebuild, GPU render, and presentation costs are included.
- Record memory and hierarchy construction/update costs; a smaller draw list alone is insufficient.
- Any cluster crossing material, normal, configured depth-span, or silhouette boundaries must refine rather than collapse.

The radius experiments show that a geometrically enclosing support disk is not automatically a raster-faithful representative. Single-disk 16 px and 8 px collapse over-expand raster coverage; 4 px retains all samples and produces no reduction. Four-quadrant proxies improve the 8 px Synthetic Cube front view substantially when each subgroup proxy uses the maximum source-surfel radius rather than a support-radius or area-sum approximation.

Follow-up Large Splats test with relaxed depth-span and projected-size gates:
- The user-reported run also passed all three test binaries: main app 103, general benchmark 53, Phase 12 benchmark 80 (236 passing test executions, no failures).
- Large Splats at target 24 px and maximum depth span 0.5 still retained all 100,000 surfels in all four views, with no collapse or culling.
- All eight CPU image comparisons were exact; 32-step selector orbit had zero membership change.
- Hierarchy build was 301.911 ms. Aggregate fixed/adaptive query totals were 295.475/304.273 ms; adaptive was about 3% slower before hierarchy cost.
- This shows depth span alone is not the only blocking gate. The default normal-cone cosine is still 0.985, with a separate silhouette guard and support-diameter test.

The benchmark now exposes a minimum-normal-cosine override (`-MinimumNormalCosine` / `--minimum-normal-cosine`), defaulting to 0.985 and applied only to the adaptive benchmark configuration. The default application/production behavior and silhouette guard are unchanged. This tool change awaits Windows verification.

Next tests: Sphere at 8 px / depth span 0.25 / normal cosine 0.985 to isolate depth on curved geometry; Large Splats at 24 px / depth span 0.5 / normal cosine 0.90 to isolate the normal-cone gate. The 0.90 value is a permissive diagnostic only; compare all eight CPU images and reject unacceptable errors. Do not promote either relaxed setting based on reduction alone.

Representative fixture result at default target 8 px / maximum depth span 0.005:
- 80 tests passed, 0 failed.
- Sphere (5,067), Hard Edge Box (4,078), Thin Cross (2,806), Overlap Lobes (4,972), Depth Scale (3,406), Closed Cavity Shell (2,817), Enclosed Channel (3,356), and Benchmark: Large Splats (100,000) all retained their complete visible source count in all four camera views.
- All 64 CPU render comparisons were exactly equal (IoU/recall/precision 1.0, contour p95 0, alpha and shared-pixel RGB errors 0).
- Hierarchy build/query costs were measured, but no sample reduction occurred; timing fluctuations with unchanged output are not a demonstrated optimization.
- The 100k Large Splats hierarchy took 344.570 ms to build, and adaptive query total (255.261 ms) was slower than fixed (246.550 ms).

The default selector therefore remains a safe retention path for these cases but has not demonstrated practical adaptive reduction on curved or complex geometry. The existing 0.005 world-unit depth-span threshold may be restrictive, though projected support size, normal coherence, or silhouette tests may also be responsible.

A benchmark-only `-MaximumDepthSpan` / `--maximum-depth-span` option now permits controlled experiments without altering the default `SelectionConfig` or production path. This latest tool change awaits Windows qualification. First isolate curved-surface behavior with Sphere at 8 px and 0.25 world-unit depth span, then test Large Splats at 24 px and 0.5 world-unit depth span. Compare all eight CPU images in each run before considering any gate changes. These values are diagnostic only, not production recommendations.

Latest user-reported Windows qualification for maximum-source-radius quadrant proxies:
- `cargo test --all-targets`: 79 passed, 0 failed; release benchmark compiled and ran.
- Source: 100,000 surfels; 8,191 hierarchy nodes; hierarchy build 182.866 ms.
- Front view: 78,890 outputs (21.11% reduction), 1,034 collapsed clusters representing 25,246 source surfels.
- Both front-lighting images: IoU 0.963933, recall 0.966068, precision 0.997712, contour p95 0 px, 8,304 candidate pixels versus 8,576 reference pixels. Mean byte errors were 0.051830 and 0.051548; mean shading byte errors were 0.020599 and 0.008449. The legacy aggregate max-byte error remained 255; it includes the leading alpha/coverage byte and cannot by itself identify an RGB shading outlier. The updated benchmark now reports maximum alpha error and maximum shared-pixel RGB error separately; those new fields await Windows qualification.
- Three-quarter, grazing, and rotated views all retained 100,000 samples and rendered exactly.
- Aggregate reduction: 5.28%. Query totals: 176.358 ms fixed vs. 174.234 ms adaptive (about 1.2% improvement), before the 182.866 ms hierarchy build. Per-view timing was mixed.
- Orbit membership churn reached 28.14%, with adjacent selected-count changes up to 21,121. No temporal image comparison was run.

This reverses most of the area-equivalent-radius regression (front IoU 0.486 to 0.964; candidate coverage 17,663 down to 8,304 pixels), but recall remains 0.966 and the rare max-byte difference remains 255. Set explicit image acceptance tolerances before calling it a quality pass. The selector still reduces samples in only one of four camera orientations and shows no useful aggregate query-time gain; hierarchy build is additional. Do not promote this to production or add hysteresis solely from membership churn. Next, isolate the remaining collapse gates with Sphere at depth span 0.25 / normal cosine 0.985 and Large Splats at depth span 0.5 / normal cosine 0.90 using the benchmark-only controls. Run a focused temporal image comparison only if these tests demonstrate useful count reduction with acceptable image quality. Measure native WGPU upload/render and end-to-end costs before deciding whether adaptive selection is worthwhile. Until all gates pass, fixed-density remains the production path and fallback.

## Non-goals

- No custom collider, Rapier integration, or collision representation changes.
- No material/lighting model changes (Phase 13).
- No full scene/asset pipeline or streaming work (Phases 19–20).
- No assumption that GPU-side culling is automatically faster than CPU selection.
- No general transparency changes; Phase 11's single-front-layer rule remains unchanged.


## Follow-up — source-proxy coverage error gate

The earlier experiments above used a projected support-sphere diameter gate. That gate has now been superseded in the implementation: total patch diameter is not a useful error measure for a cluster represented by twelve real source surfels. A large patch can still be closely represented by distributed source proxies, while a compact-looking patch with an isolated sample can have a large coverage hole.

The selector now constructs its actual 4-by-3 quantile representatives before accepting a candidate. Projected centers are converted through the same integer pixel conversion as the renderer. Each source footprint is bounded against the assigned representative's guaranteed center pixel, adding the source disk radius when the renderer draws a disk and deliberately not crediting extra coverage from the proxy disk. This assigned bound is conservative relative to choosing the nearest representative. Proxies remain unchanged source surfels, so the candidate coverage is a subset of the original source union. The support sphere remains exclusively responsible for conservative culling.

`SelectionConfig::maximum_proxy_coverage_error_pixels` is the error budget. The runtime currently uses 4 px; that is a provisional threshold, not a quality approval. The legacy `-TargetPixels` / `--target-pixels` spelling is still accepted, but its value now means proxy coverage error rather than whole-cluster diameter. Material, normal-cone, depth-span, silhouette, and minimum-source gates remain in force. Fixed-density benchmark selection now disables collapsing explicitly.

The new dense-patch and isolated-gap tests, explicit fixed-density control, and revised benchmark diagnostics are committed. **Windows tests and visual qualification are pending.** The old projected-diameter benchmark results remain historical evidence for the previous gate and must not be presented as results for this new acceptance method.


## Field Demo quality feedback — proxy coverage gate

The first runtime test using the new proxy-coverage metric reduced Field Demo output from 163,988 to 103,533 surfels (36.87%) with 2,596 collapsed clusters and no culling. The user reported the image was splotchy. Treat this as a failed image-quality result, not an optimization pass.

The live runtime's maximum proxy-coverage error was reduced from 4 px to 1 px for the next validation. The two stale scene-cache fixed-density test configurations were also changed to set `enable_cluster_collapse: false` explicitly. Both changes await Windows validation. Do not increase the error allowance merely to improve the reduction percentage. The representative selection strategy needs to preserve image continuity, not only bound center displacement.


## Follow-up — variable-count proxy coverage

The live adaptive CPU selector now uses deterministic farthest-point coverage instead of a fixed 4-by-3 / twelve-proxy grid. It starts from a central source surfel and adds the source with the largest remaining screen-space footprint gap until the configured error bound is met. It can use up to 48 source proxies per cluster, but always fewer than the cluster's source count; if the cap is reached before satisfying the bound, the node is not collapsed.

This is intended to spend additional representatives only where needed, retaining a tight coverage bound without imposing twelve representatives on every small patch. The 1 px runtime limit remains unchanged. Tests cover one-pixel planar collapse, isolated regions, and grids requiring more than twelve proxies. The user has confirmed the prior fixture-corrected all-target test suite is green; this newer selector implementation is **not yet Windows-validated**. Keep fixed-density as the reference and adaptive mode opt-in until the new tests and Field Demo image review pass.


The tests no longer assume a fixed twelve-proxy result. Refit and runtime checks assert source preservation and nonempty reduction instead, while the one-pixel planar fixtures explicitly share a raster row. These test follow-ups are not yet Windows-validated.


A final cap-exhaustion regression was added in commit `5c47b2a`: a dense grid requiring more than 48 proxies must not collapse; the selector must retain the full source set and report the remaining coverage error. This completes the intended fail-open behavior at the representative cap. It is included in the pending Windows validation.
