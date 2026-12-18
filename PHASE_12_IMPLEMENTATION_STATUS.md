# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B deterministic CPU prototype implemented; dropdown and benchmark fixture coverage expanded; CPU image-comparison and selector-orbit diagnostics implemented. Windows baseline validation passed before the latest changes (76 tests; both release binaries built; Native WGPU app launched). A subsequent all-target run reported 122 passed / 1 failed: the new transparency dropdown entry had been inserted twice. The duplicate catalogue entry was removed in commit `5c402f`; this correction still needs a fresh Windows run. Target-machine image metrics, temporal behavior, native GPU cost, and end-to-end performance qualification remain pending.  
**Branch:** phase/12-adaptive-surfel-density-visibility  
**Parent commit:** fc9ea6b9c92cb28cd178ce64bab7f5257b15a266

## Implemented in the prototype

- Deterministic longest-axis median-split hierarchy over an immutable source surfel array.
- Per-node support sphere that encloses each source surfel's support disk.
- Representative position/normal, conservative normal-cone bound, material-uniformity flag, source range, and stable source-order key.
- Conservative viewport and near-plane pruning with fail-open handling for non-finite projected intermediates.
- View-dependent cluster collapse only for small, same-material, normal-coherent clusters whose view-space depth span remains within tolerance and whose normal cone stays away from the silhouette guard band.
- Stable output ordering, selection statistics, input validation, and unit tests covering invalid data, fixed-density behavior, planar collapse, material/normal/depth discontinuities, silhouettes, offscreen/near-plane rejection, and stable order.

## Live application viewer

- The default `perfectengine` application now has a top-left FPS badge and a scene dropdown backed by a renderer-independent interactive fixture catalogue.
- Selecting a scene clears and replaces the live renderer contents. The menu includes the Teapot + Cube baseline, individual assets, one canonical entry for each simple primitive, every Phase 11 geometry/render fixture, and synthetic benchmark stress cases.
- Removed redundant `Field Object: Sphere`, `Field Object: Rounded Box`, and `Field Object: Capsule` aliases; removed the misleading `Field Object: Cutout` entry, which was only a small solid sphere.
- Added benchmark profiles for a 350k synthetic sphere, synthetic cube, high-overlap data, large splats, and 8x duplicated independent-overlap layers.
- The live viewer still uses coarser sampling where appropriate; qualification inputs are built separately with caller-selected sampling error so the selector is compared at Phase 11's 0.15 normalized sampling target by default.
- Projection defaults are mode-aware: geometry fixtures scaled by 100 use 0.64 pixels per scaled world unit (64 pixels per original unit); the retained unit-scale `--shape` benchmark uses 18 pixels per unit. `-ProjectionScale` overrides auto selection.
- HUD input is kept separate from camera dragging; mouse wheel scrolls the open menu and retains its normal light-intensity behavior when the menu is closed.
- All four renderer modes draw the overlay through SDL after presenting the scene texture. Legacy Pixel renderers receive the calibrated surfel-to-Pixel adapter for geometry fixtures.
- The default fixed-density renderer path is unchanged; the Phase 12 hierarchy is not enabled by scene selection.

## Phase 12C diagnostics added

- Expanded `phase12-visibility-benchmark` from three primitive-only inputs to the geometry-backed Phase 11 fixture family plus synthetic stress profiles and the coplanar depth-tie fixture.
- Retained `--shape sphere|rounded-box|capsule` for compatibility; added `--fixture <name>` and `--all-fixtures`.
- Added a deterministic 32-step orbit that reports adjacent selected-set Jaccard churn and selected-count changes.
- Added optional `-TemporalComparison` / `--temporal-comparison`: the same 32 camera poses render fixed-density and adaptive CPU frames, then compare signed per-channel frame-to-frame changes. It reports mean fixed/adaptive motion deltas plus mean, p95, and max temporal delta divergence. This is a diagnostic, not a perceptual metric or approved pass threshold.
- Added optional CPU image comparison (`-RenderComparison`) using the production off-screen oriented-surfel rasterizer. It compares the visible fixed-density result with adaptive output across four Phase 11 camera orientations and two light placements, reporting IoU, recall, precision, contour p95, byte/shading errors, and comparison time.
- Image comparison uses the fixed-density renderer output as its reference; it does not establish agreement with the analytic surface, native WGPU parity, or end-to-end performance.
- The all-fixture selector sweep intentionally excludes Teapot/Cube asset loading and `Transparency: Single Layer`; the latter's alpha values are not represented by the current `Surfel` record.

## Not yet qualified

- Windows `cargo test --all-targets` passes (76 passed, 0 failed); `perfectengine` and `phase12-visibility-benchmark` release builds pass, and the application was launched in Native WGPU mode.
- The selector is not connected to the CPU or native WGPU production renderer.
- The CPU fixed-density versus adaptive image-comparison path is implemented, but no target-machine image metrics have been run or reviewed yet.
- No analytic-reference comparison or native WGPU fixed-density/adaptive image comparison exists yet.
- Image-space temporal comparison is now implemented but has not yet been run on the target machine; inspect its per-step output and compare it with the existing membership orbit.
- GPU input re-upload, GPU stage, memory, and end-to-end frame costs have not been measured.
- No production/default behavior has changed.

## Immediate qualification

First compile and test all targets, then run a representative thin-feature comparison:

~~~powershell
cargo test --all-targets
cargo build --release --bin perfectengine
cargo build --release --bin phase12-visibility-benchmark
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Thin Limit Slab" -RenderComparison
.\scripts\benchmark-phase12-visibility.ps1 -Fixture "Thin Limit Slab" -TemporalComparison
~~~

Run the full geometry-backed Phase 11 and synthetic stress matrix:

~~~powershell
.\scripts\benchmark-phase12-visibility.ps1 -AllFixtures -RenderComparison
~~~

The complete matrix is intentionally heavier, especially for the 350k-sphere and 8x-overlap cases. Review image metrics, the selector-membership orbit, and temporal frame-delta divergence together; none is a pass by itself. Phase 12 still requires image-space temporal testing, native WGPU cost/quality comparison, memory/upload accounting, and end-to-end savings before promotion.
