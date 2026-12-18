# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** Initial deterministic CPU prototype implemented; compile, target-machine tests, visual comparison, temporal sweep, and end-to-end performance qualification pending.  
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
- Selecting a scene clears and replaces the live renderer contents; the menu includes the default Teapot + Cube scene, individual assets/field objects, and Phase 11 geometry/render fixtures.
- HUD input is kept separate from camera dragging; mouse wheel scrolls the open menu and retains its normal light-intensity behavior when the menu is closed.
- All four renderer modes draw the overlay through SDL after presenting the scene texture. Legacy Pixel renderers receive the calibrated surfel-to-Pixel adapter for geometry fixtures.
- The default fixed-density renderer path is unchanged; the Phase 12 hierarchy is not enabled by scene selection.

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
