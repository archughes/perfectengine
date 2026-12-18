# Phase 11 — Renderer Stabilization and Visual Coverage

**Status:** In progress — expanded analytic fixtures and repeatable GPU/CPU capture orchestration implemented; target-machine qualification and visual review remain outstanding.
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

Regression tests verify that each fixture contains the origin, produces 256 deterministic radial surface references with bounded SDF residual, and generates repeatable surfel positions, normals, radii, and material IDs.

`scripts/qualify-phase11.ps1` now:
- repeats the Phase 8 comparison pipeline twice by default;
- repeats all eleven new fixtures through the same native GPU/CPU renderer comparison;
- organizes fixture outputs by category and pass under `results/phase11/quality`;
- SHA-256 compares PNGs across both passes;
- runs all-target Rust tests, the release build, all four renderer smoke modes, and both forced fallback mappings;
- inventories historical Phase 8/9 report availability.

Existing Phase 7/8 metrics and thresholds are not relaxed. Phase 9's benchmark matrix is not repeated.

## Important coverage boundary

Most fixtures sample one implicit field and its exposed zero set. `independent-overlap-layers` is the exception: it separately samples three offset spheres, combines their surfel sets, and compares the resulting overlapping depth layers through the existing CPU/GPU frame renderers. It does not yet cover arbitrary production scene graph objects or translucent/coplanar material rules. The current concavity fixture tests an open notch; a closed cavity and narrow interior region remain future fixture variants.

## Validation performed here

- Inspected the renderer benchmark, analytic field constructors, Phase 7–10 scripts, Phase 8 summary tool, and renderer-mode smoke conventions.
- Added and reviewed fixture source, regression tests, and PowerShell orchestration through GitHub.
- No Rust tests/builds, PowerShell run, native WGPU capture, image inspection, or GTX 650 interactive check has been executed in this environment. Changes remain uncompiled until target-machine validation.

## Outstanding evidence

- Review retained `results/phase8` and `results/phase9` images/reports on the user's machine.
- Run Phase 11 on Windows/Vulkan/GTX 650/driver 475.14.
- Inspect all CPU/GPU/difference captures and new fixture reports, including maximum and contour errors.
- Perform interactive camera/light/resize/minimize/restore/shutdown checks for native and legacy GPU.
- Inspect the independent multi-object depth-layer captures; add coplanar tie-breaking or production scene-graph coverage if visual review shows it is needed.
- Fix demonstrated defects and document accepted limitations with reproduction scenes.

## Exit status

**Not complete.** No claim of successful build, visual parity, interactive stability, or defect-free target hardware is made until the required local evidence is collected.
