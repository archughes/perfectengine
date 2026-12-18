# Phase 11 — Manual Visual and Interactive Review

This record supplements `scripts/qualify-phase11.ps1`. The user confirms that all expanded Phase 11 captures have now been visually inspected and verified, including production-object, coplanar-tie, transparency, scale-sweep, thin-limit slab, closed-cavity, and enclosed-channel captures. Historical Phase 8/9 visual review and native/legacy GPU interaction, camera/light, resize, minimize/restore, and shutdown checks are user-reported complete. No Phase 11 capture remains awaiting inspection.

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
| Left mouse drag | Object/camera rotation | User-reported pass |
| Right mouse drag | Move light | User-reported pass |
| Mouse wheel | Change light intensity | User-reported pass |
| Middle mouse + Ctrl + left drag | Rotate light | User-reported pass |
| Repeated resize | Valid render target; no stuck frame | User-reported pass |
| Very small dimensions | No invalid allocation/crash | User-reported pass |
| Maximize and restore | Rendering resumes correctly | User-reported pass |
| Minimize and restore | Zero-size events ignored; last valid target retained | User-reported pass |
| Move camera while resizing | Both interactions remain responsive | User-reported pass |
| Change light while resizing | Lighting state remains valid | User-reported pass |
| Close during rendering | Clean shutdown | User-reported pass |

For every failure record renderer mode, exact dimensions, sequence, console diagnostics, and a screenshot/log where possible. Do not treat the Phase 10 automated resize smoke as proof of minimize/restore correctness.

## New fixture coverage matrix

The Phase 8 analytic fixtures (sphere, rounded box, capsule, composite) remain useful baseline controls. Phase 11 must add independently addressable fixtures for:

| Category | Required isolated cases | Status |
|---|---|---|
| Hard edges/corners | sharp box, narrow bevel, small detail | Implemented: hard-edge box and narrow-bevel box; small detail has a separate fixture |
| Thin geometry | wall, strip, rod, near-sampling-limit feature | Implemented: cross, strip, rod, plus `thin-limit-slab` (0.024-unit thickness at 0.15 target error); both slab faces have a regression check |
| Concavity / interior voids | recessed surface, closed cavity, narrow interior region | Implemented: open capsule-cut notch, closed spherical cavity, and enclosed capsule channel |
| Overlap/depth | intersecting lobes, independent depth layers, partial occlusion | Implemented: independently cached parent/child scene objects, separate roots, intersecting lobes, and independent depth layers |
| Depth/scale | near/far objects, scale sweep, high-contrast small feature | Implemented: near/far depth fixture, a 4.2:1 four-object scale sweep, and a small protruding feature |
| Lighting/material | controlled normals/colors, back/side/grazing light | Implemented baseline: three material IDs across a multi-lobe fixture and eight fixed light/view combinations |

Fixtures should be deterministic, named, parameterized, and independently addressable by the benchmark executable. Add regression tests for fixture construction and repeated surfel-generation checksums. CPU/GPU parity remains a diagnostic comparison; it does not establish that both implementations are visually correct.


## Production-style object composition

`geometry::scene::ProceduralScene` now holds a depth-first hierarchy of `SceneNode` objects. Nodes may carry a `ProceduralGeometry`, act as transform parents, and own children. Each geometry retains an independent world-space cache keyed by field revision, the complete root-to-node transform path, sampler configuration, and bounds. Moving an ancestor invalidates only affected descendants; flattening is stable in node/child insertion order. Nodes and geometry can be added, inspected, mutated, and removed. The `procedural-object-scene` fixture exercises nested transformed children plus a separate root object through both CPU and native WGPU renderers.

This is a procedural geometry scene graph, not yet the full scene/asset pipeline: there are no shared GPU geometry/material resources, instancing, camera/light nodes, spatial culling, or asynchronous asset loading. Those belong to the later scene/asset and scalability phases.

## Coplanar ownership rule

Opaque surfels at equal depth use stable input order: the first input surfel owns the pixel. CPU uses strict greater-than depth replacement; GPU first chooses maximum ordered depth, then minimum global input index. Signed positive/negative zero are normalized to the same depth key. `coplanar-depth-tie` captures make this visible with distinct colors.

## Translucent material rule

- Alpha 0 is invisible.
- Alpha 1 follows the opaque depth/ownership path.
- Fractional alpha uses the nearest transparent surfel in front of the nearest opaque surface and blends it over that opaque surface (or transparent background).
- Opaque surfaces win equal-depth ties; equal-depth translucent surfaces use the earliest input surfel.
- Only one translucent surface contributes per pixel. Multiple transparent layers are not composited; this is not general order-independent transparency.

The `translucent-single-layer` fixture covers foreground blending, transparent occlusion, and fully transparent samples. The report marks ordinary SDF sampling coverage as n/a for render-only fixtures whose actual GPU set is assembled separately.

## Remaining geometric coverage limits

The open-notch fixture remains useful for recessed silhouettes; separate fixtures now cover a closed spherical cavity and an enclosed narrow capsule channel. The scene graph supports nested transforms and independent geometry caches, but not the complete scene/asset pipeline, shared GPU resources, instancing, or spatial culling. Multi-layer transparency is still not composited; only the nearest translucent surface contributes per pixel.
