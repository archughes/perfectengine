# Phase 11 — Manual Visual and Interactive Review

This checklist supplements `scripts/qualify-phase11.ps1`. It is intentionally manual where the existing harness cannot reproduce real SDL window-manager behavior or human visual inspection.

## Historical capture review

Locate and inspect, rather than infer from JSON metrics:

- `results/phase8/REPORT.md` and every retained Phase 8 CPU/GPU/difference PNG.
- `results/phase9/REPORT.md`, analytic fixture captures, and teapot CPU/GPU/difference captures.
- Record missing artifacts explicitly. Do not claim a visual review based only on metric tables.

For each fixture/view compare CPU reference, native WGPU, and difference image. Inspect:

- silhouette and contour displacement;
- missing/extra coverage, holes, speckling, and unstable edges;
- normal orientation and shading discontinuities;
- depth/overlap ordering;
- material/color preservation;
- thin features and small details;
- maximum error as well as mean error.

Retain the original Phase 7/8 thresholds. Use the maximum error and contour metrics to identify localized defects that averages can hide.

## Interactive target matrix

Target: Windows, Vulkan, NVIDIA GTX 650, driver 475.14, 800x600 baseline.

Launch and record actual renderer diagnostics for:

```powershell
cargo run --release -- gpu-info framerate
cargo run --release -- renderer=surfel-gpu gpu-info framerate
cargo run --release -- renderer=legacy-gpu gpu-info framerate
cargo run --release -- renderer=surfel-gpu teapot
cargo run --release -- renderer=surfel-gpu surfel-demo
```

Verify native and legacy GPU paths separately:

| Input/action | Expected behavior | Result / notes |
|---|---|---|
| Left mouse drag | Object/camera rotation | Pending |
| Right mouse drag | Move light | Pending |
| Mouse wheel | Change light intensity | Pending |
| Middle mouse + Ctrl + left drag | Rotate light | Pending |
| Repeated resize | Valid render target; no stuck frame | Pending |
| Very small dimensions | No invalid allocation/crash | Pending |
| Maximize and restore | Rendering resumes correctly | Pending |
| Minimize and restore | Zero-size events ignored; last valid target retained | Pending |
| Move camera while resizing | Both interactions remain responsive | Pending |
| Change light while resizing | Lighting state remains valid | Pending |
| Close during rendering | Clean shutdown | Pending |

For every failure record renderer mode, exact dimensions, sequence, console diagnostics, and a screenshot/log where possible. Do not treat the Phase 10 automated resize smoke as proof of minimize/restore correctness.

## New fixture coverage matrix

The Phase 8 analytic fixtures (sphere, rounded box, capsule, composite) remain useful baseline controls. Phase 11 must add independently addressable fixtures for:

| Category | Required isolated cases | Status |
|---|---|---|
| Hard edges/corners | sharp box, narrow bevel, small detail | Implemented: hard-edge box and narrow-bevel box; small detail has a separate fixture |
| Thin geometry | wall, strip, rod, near-sampling-limit feature | Implemented: cross, strip, and rod; sampling-limit behavior still needs visual assessment |
| Concavity | recessed surface, open cavity, narrow interior region | Partial: sphere with a capsule-cut notch; closed cavity and narrow interior remain |
| Overlap/depth | intersecting lobes, partial occlusion, near/far objects | Partial: intersecting multi-material lobes and depth/scale union fixtures |
| Depth/scale | near/far objects, scale sweep, high-contrast small feature | Implemented baseline: different-sized near/far lobes and a small protruding feature; scale sweep pending |
| Lighting/material | controlled normals/colors, back/side/grazing light | Implemented baseline: three material IDs across a multi-lobe fixture and eight fixed light/view combinations |

Fixtures should be deterministic, named, parameterized, and independently addressable by the benchmark executable. Add regression tests for fixture construction and repeated surfel-generation checksums. CPU/GPU parity remains a diagnostic comparison; it does not establish that both implementations are visually correct.


## Scope limitation: independent depth layers

The analytic fixture harness constructs one implicit field and samples its exposed zero set. The new overlap fixtures therefore qualify intersecting SDF solids and their visible union boundary; they do not yet qualify arbitrary independent, near-coplanar surfel layers or a separate object's depth buffer occlusion. Do not mark that portion complete based on `overlap-lobes`. If the production scene path exposes multiple independently sampled objects, add a separate multi-object renderer fixture there without creating a competing test framework.
