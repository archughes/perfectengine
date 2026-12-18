# Phase 11 — Renderer Stabilization and Visual Coverage

**Status:** Expanded qualification implementation is on the Phase 11 branch. The user reports the original 11-fixture automated run and original manual/interactive checks passed. The current 18-fixture extension has not yet been rerun or visually reviewed.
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
| Thin geometry | `thin-cross`, `thin-strip`, `thin-limit-slab`, `thin-rod` (0.024-unit slab at 0.15 target error) |
| Concavity | `concave-notch` (sphere with a capsule-cut notch) |
| Overlapping solids | `overlap-lobes`, `independent-overlap-layers` (separately sampled, offset spheres) |
| Depth and scale | `depth-scale`, `small-detail` |
| Lighting/material | `lighting-material` (three material IDs) |
| Production object composition | `procedural-object-scene` (nested parent transform with independently cached sphere/rounded-box children and a separate capsule root) |
| Coplanar ownership | `coplanar-depth-tie` (three exact-depth, distinct-color surfels) |
| Transparency | `translucent-single-layer` (opaque background, nearer/farther alpha layers, alpha-zero sample) |
| Scale sweep | `scale-sweep` (four independently cached sphere sizes, 4.2:1 radius range) |
| Closed cavity | `closed-cavity-shell` (spherical shell with a sealed inner void) |
| Enclosed interior channel | `enclosed-channel` (capsule-shaped void fully enclosed by a spherical solid) |

Analytic single-field fixtures verify an inside origin, 256 deterministic radial surface references, and bounded SDF residuals. Scene/render-only fixtures use dedicated tests for nested transform composition, independent cache invalidation, coplanar ownership, alpha behavior, scale levels, and preservation of closed-cavity/interior-channel material surfaces.

`scripts/qualify-phase11.ps1` now:
- repeats the Phase 8 comparison pipeline twice by default;
- repeats all eighteen new fixtures through the same native GPU/CPU renderer comparison;
- organizes fixture outputs by category and pass under `results/phase11/quality`;
- SHA-256 compares PNGs across both passes;
- runs all-target Rust tests, the release build, all four renderer smoke modes, and both forced fallback mappings;
- inventories historical Phase 8/9 report availability.

Existing Phase 7/8 metrics and thresholds are not relaxed. Phase 9's benchmark matrix is not repeated.

## Important coverage boundary

Most analytic fixtures sample one implicit field and its exposed zero set. `independent-overlap-layers` separately samples three offset spheres. `procedural-object-scene` uses the `ProceduralScene` hierarchy: a transformed parent owns two independently cached child objects and a separate root object provides a third. Each world cache is keyed by field revision and the complete ancestor-transform path, then rendered in stable depth-first order.

Opaque coplanar ownership is deterministic: the earliest input surfel wins. Fractional alpha blends only the nearest transparent surface over the nearest opaque surface; alpha 0 is invisible and alpha 1 is opaque. Multiple transparent layers are not composited. The new fixtures cover a parent/child procedural scene graph, a four-level scale sweep, a sealed spherical cavity, and a narrow enclosed channel. The scene graph is not yet the complete scene/asset pipeline, and the alpha rule is not a general multi-layer glass/material system.

## Validation performed here

- Inspected the renderer benchmark, analytic field constructors, Phase 7–10 scripts, Phase 8 summary tool, and renderer-mode smoke conventions.
- Added a hierarchical procedural scene graph with nested transforms, independently revisioned per-object world caches, stable depth-first flattening, ancestor-transform invalidation tests, and a regression proving that moving one parent reuses an unrelated root's existing sample cache.
- Added direct CPU coplanar-depth ownership tests; the native GPU pipeline resolves exact-depth ties to the lowest stable global input index.
- Added a deterministic single-translucent-layer rule to CPU and native WGPU renderers, with straight-alpha output, cached CPU alpha classification, opaque-only second-pass/dispatch bypass, foreground blending, opaque occlusion, zero-alpha, GPU shader-contract tests, and a three-frame regression for stale CPU transparency owners.
- Added seven new capture fixtures: production object hierarchy, coplanar tie, translucency, 4.2:1 scale sweep, closed cavity, enclosed channel, and a near-sampling-limit thin slab. The expanded suite now has 18 fixture comparisons / 144 camera-light views.
- Source was inspected through GitHub, but no Rust tests/build, PowerShell run, or new GPU capture has been executed in this environment. The current extension remains uncompiled and unqualified.

## Outstanding evidence

- The user reports the original Phase 8/9 image review and original native/legacy GPU camera/light/resize/minimize/restore/shutdown checks complete.
- Re-run the expanded 18-fixture suite on Windows/Vulkan/GTX 650/driver 475.14 after the current code changes.
- Inspect CPU/GPU/difference captures for `procedural-object-scene`, `coplanar-depth-tie`, `translucent-single-layer`, `scale-sweep`, `thin-limit-slab`, `closed-cavity-shell`, and `enclosed-channel`, including maximum and contour errors.
- Run the updated all-target tests and release build; this report does not claim they have been run against the current branch head.
- Fix demonstrated defects and document accepted limitations with reproduction scenes.

## Exit status

**Not complete.** The pre-extension 11-fixture Phase 11 baseline was reported green by the user. The current 18-fixture extension has not yet been compiled, tested, captured, or visually inspected on the target machine.
