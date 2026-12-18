# Phase 12 — Adaptive Surfel Density and Visibility

**Status:** Initial deterministic CPU prototype implemented; compile, target-machine tests, visual comparison, temporal sweep, and end-to-end performance qualification pending.  
**Branch:** phase/12-adaptive-surfel-density-visibility  
**Parent commit:** fc9ea6b9c92cb28cd178ce64bab7f5257b15a266

## Implemented in the prototype

- Deterministic longest-axis median-split hierarchy over an immutable source surfel array.
- Per-node support sphere that encloses each source surfel's support disk.
- Representative position/normal, conservative normal-cone bound, material-uniformity flag, source range, and stable source-order key.
- Conservative viewport and near-plane pruning with fail-open handling for non-finite projected intermediates.
- View-dependent cluster collapse only for small, same-material, normal-coherent clusters whose normal cone stays away from the silhouette guard band.
- Stable output ordering, selection statistics, input validation, and unit tests covering invalid data, fixed-density behavior, planar collapse, material/normal discontinuities, silhouettes, offscreen/near-plane rejection, and stable order.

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
