# Phase 11 — Renderer Stabilization and Visual Coverage

**Status:** Expanded qualification implementation is on the Phase 11 branch. The user reports the original 11-fixture automated run and original manual/interactive checks passed. The current 14-fixture extension has not yet been rerun or visually reviewed.
**Branch:** `phase/11-renderer-stabilization`
**Base:** `048a84b2180fa61785aa39264f3615a743147490`

## Repository audit

- Phase 7 provides the analytic fixture and image-metric conventions.
- Phase 8 compares native WGPU oriented surfels against the CPU oriented-surfel renderer and captures eight camera/light combinations per fixture.
- Phase 9 owns the repeated performance matrix and is not rerun here.
- Phase 10 covers four renderer modes, automated resize smoke, and both forced fallback mappings.
- Historical Phase 8/9 captures are local artifacts and are not assumed to be present in a clean checkout.

## Phase 11 implementation

The existing `geometry-benchmark` fixture selector now includes:

| Category | Fixtures |
|---|---|
| Hard edges | `hard-edge-box`, `narrow-bevel-box` |
| Thin geometry | `thin-cross`, `thin-strip`, `thin-rod` |
| Concavity | `concave-notch` (sphere with a capsule-cut notch) |
| Overlapping solids | `overlap-lobes`, `independent-overlap-layers` (separately sampled, offset spheres) |
| Depth and scale | `depth-scale`, `small-detail` |
| Lighting/material | `lighting-material` (three material IDs) |
| Production object composition | `procedural-object-scene` (independently transformed and cached sphere, rounded box, capsule) |
| Coplanar ownership | `coplanar-depth-tie` (three exact-depth, distinct-color surfels) |
| Transparency | `translucent-single-layer` (opaque background, nearer/farther alpha layers, alpha-zero sample) |

Regression tests verify that each fixture contains the origin, produces 256 deterministic radial surface references with bounded SDF residual, and generates repeatable surfel positions, normals, radii, and material IDs.

`scripts/qualify-phase11.ps1` now:
- repeats the Phase 8 comparison pipeline twice by default;
- repeats all fourteen new fixtures through the same native GPU/CPU renderer comparison;
- organizes fixture outputs by category and pass under `results/phase11/quality`;
- SHA-256 compares PNGs across both passes;
- runs all-target Rust tests, the release build, all four renderer smoke modes, and both forced fallback mappings;
- inventories historical Phase 8/9 report availability.

Existing Phase 7/8 metrics and thresholds are not relaxed. Phase 9's benchmark matrix is not repeated.

## Important coverage boundary

Most analytic fixtures sample one implicit field and its exposed zero set. `independent-overlap-layers` separately samples three offset spheres. `procedural-object-scene` uses the `ProceduralScene` hierarchy: a transformed parent owns two independently cached child objects and a separate root object provides a third. Each world cache is keyed by field revision and the complete ancestor-transform path, then rendered in stable depth-first order.

Opaque coplanar ownership is deterministic: the earliest input surfel wins. Fractional alpha blends only the nearest transparent surface over the nearest opaque surface; alpha 0 is invisible and alpha 1 is opaque. Multiple transparent layers are not composited. The new fixtures test these rules, but they do not establish a complete hierarchical scene graph or general glass/material system. The concavity fixture remains an open notch rather than a closed cavity.

## Validation performed here

- Inspected the renderer benchmark, analytic field constructors, Phase 7–10 scripts, Phase 8 summary tool, and renderer-mode smoke conventions.
- Added a flat independently cached procedural-object scene collection and a renderer fixture built from separate translated/rotated/scaled objects.
- Added direct CPU coplanar-depth ownership tests; the native GPU pipeline resolves exact-depth ties to the lowest stable global input index.
- Added a deterministic single-translucent-layer rule to CPU and native WGPU renderers, plus foreground-blending, opaque-occlusion, zero-alpha, and GPU shader-contract tests.
- Added three new capture fixtures and expanded the report to 14 fixture comparisons / 112 camera-light views.
- Source was inspected through GitHub, but no Rust tests/build, PowerShell run, or new GPU capture has been executed in this environment. The current extension remains uncompiled and unqualified.

## Outstanding evidence

- The user reports the original Phase 8/9 image review and original native/legacy GPU camera/light/resize/minimize/restore/shutdown checks complete.
- Re-run the expanded 14-fixture suite on Windows/Vulkan/GTX 650/driver 475.14 after the current code changes.
- Inspect CPU/GPU/difference captures for `procedural-object-scene`, `coplanar-depth-tie`, and `translucent-single-layer`, including maximum and contour errors.
- Run the updated all-target tests and release build; this report does not claim they have been run against the current branch head.
- Fix demonstrated defects and document accepted limitations with reproduction scenes.

## Exit status

**Not complete.** The pre-extension Phase 11 baseline was reported green by the user. The current 14-fixture extension has not yet been compiled, tested, captured, or visually inspected on the target machine.
