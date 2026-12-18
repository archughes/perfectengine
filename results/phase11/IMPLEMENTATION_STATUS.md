# Phase 11 — Renderer Stabilization and Visual Coverage

**Status:** Phase 11 visual qualification is complete. The user reports the expanded 18-fixture / 144-view capture set was run and all captures were visually inspected and verified.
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

## Final target-machine evidence reported by the user

- Windows 10 build 19045; NVIDIA GeForce GTX 650 / Vulkan.
- Eighteen fixtures and 144 camera/light view comparisons were generated.
- All captures, including production-object scene, coplanar tie, transparency, scale sweep, thin-limit slab, cavity, and enclosed channel, have been visually inspected and verified by the user.
- Reported minimum IoU: 1.0000; minimum CPU recall: 1.0000; minimum GPU precision: 1.0000.
- Reported maximum contour p95: 0.00 px; maximum byte error: 16 on small-detail; maximum shading error: 0.0019 on small-detail.
- Thin-limit slab coverage p95: 0.0268, within target.

The report excerpt supplied for this final visual confirmation did not include console output for the complete all-target Rust test, release build, and smoke sequence. Those specific checks are therefore not recorded as newly verified at the final Phase 11 head. The historical Phase 8/9 visual and interactive checks remain user-reported complete.

## Exit status

**Visual qualification complete.** The fixed-density CPU/native-WGPU path remains the reference baseline for Phase 12. Phase 11's documented limitations remain: single-front-layer transparency, no shared GPU asset/instancing resources, and no full scene/asset pipeline or spatial culling.
