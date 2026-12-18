# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** 12A/12B deterministic CPU prototype implemented; fixture coverage and selector-orbit diagnostics expanded. Current branch changes require compile/test verification; image parity, visual temporal stability, GPU cost, and end-to-end performance qualification remain pending.  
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
- HUD input is kept separate from camera dragging; mouse wheel scrolls the open menu and retains its normal light-intensity behavior when the menu is closed.
- All four renderer modes draw the overlay through SDL after presenting the scene texture. Legacy Pixel renderers receive the calibrated surfel-to-Pixel adapter for geometry fixtures.
- The default fixed-density renderer path is unchanged; the Phase 12 hierarchy is not enabled by scene selection.

## Phase 12C diagnostics added

- Expanded `phase12-visibility-benchmark` from three primitive-only inputs to the geometry-backed Phase 11 fixture family plus synthetic stress profiles and the coplanar depth-tie fixture.
- Retained `--shape sphere|rounded-box|capsule` for compatibility; added `--fixture <name>` and `--all-fixtures`.
- Added a deterministic 32-step orbit that reports adjacent selected-set Jaccard churn and selected-count changes. This is a selector-membership diagnostic only, not an image-space popping metric.
- The all-fixture selector sweep intentionally excludes Teapot/Cube asset loading and `Translucent Single Layer`; the latter's alpha values are not represented by the current `Surfel` record.

## Not yet qualified

- Rust compilation and cargo test --all-targets have not been run on the target machine.
- The selector is not connected to the CPU or native WGPU production renderer.
- No full-density versus selected-image parity/error report exists yet.
- No camera-motion temporal stability sweep has been run.
- GPU input re-upload, GPU stage, memory, and end-to-end frame costs have not been measured.
- No production/default behavior has changed.

## Immediate qualification

Run:

~~~powershell
.\scripts\benchmark-phase12-visibility.ps1
~~~

Repeat the benchmark for each shape:

~~~powershell
.\scripts\benchmark-phase12-visibility.ps1 -Shape sphere
.\scripts\benchmark-phase12-visibility.ps1 -Shape rounded-box
.\scripts\benchmark-phase12-visibility.ps1 -Shape capsule
~~~

Treat selector reduction as diagnostic only. Phase 12 does not pass until image error, temporal behavior, and end-to-end savings have been measured against the Phase 11 fixed-density reference.
