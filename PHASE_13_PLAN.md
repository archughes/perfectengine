# Phase 13 — Materials and Advanced Lighting

**Branch:** `phase/13-materials-advanced-lighting`  
**Base:** `main` at `73ac5723d344023ed1f4f92156b5cfa36d65a5d8`  
**Status:** Phase 13A contract implementation  
**Production renderer:** native WGPU oriented surfels remain the no-argument default. Phase 13 must not regress or silently replace this path.

## Goal

Introduce an explicit material model and a stable lighting contract that use oriented-surfel normals and tangent frames. Build a CPU reference and native-WGPU implementation with measured agreement before layering on expensive effects.

## Baseline facts

- `src/types/light.rs` currently defines one point light as `Light { x, y, z, intensity }`.
- `src/geometry/sampling.rs` defines geometry `Surfel { position, normal, radius, material_id }`. The procedural field sampler already preserves material IDs.
- `src/graphics/adaptive_surfel_renderer.rs` maps material IDs to RGBA through `material_color`; this is currently a palette, not a material system.
- `src/graphics/surfel_renderer.rs` defines the application-facing `RenderSurfel { position, normal, radius, color }`. Preparation derives a tangent and bitangent from the normal.
- CPU shading is in `shade_surfel` in `src/graphics/surfel_renderer.rs`.
- Native WGPU shading is in `shade` in `src/graphics/surfel_resolve_shader.wesl`. The CPU and WGSL implementations currently duplicate a simple point-light diffuse calculation with ambient floor and inverse-distance attenuation.
- `src/graphics/gpu_surfel_renderer.rs` packs surfels into five `vec4`-equivalent fields and mirrors `src/types/uniforms.rs` in several WESL shaders. Any layout change must update the Rust and shader declarations together and keep alignment/binding limits explicit.
- Existing oriented surfels carry tangent and bitangent axes through preparation and the GPU transform stage, so the representation can support orientation-dependent specular response.

## Work sequence

### 13A — Material and lighting contracts

1. Define an explicit, validated material description separate from geometry sampling. Initial parameters should cover base color, opacity, roughness, metallic, and an optional specular control. Define color-space and parameter-range semantics instead of leaving them implicit.
2. Define a stable material lookup/assignment path from procedural `material_id` through scene/renderer preparation to CPU and GPU shading. Avoid expanding every surfel with redundant material fields unless measurements show that is the best layout.
3. Preserve compatibility for existing `RenderSurfel.color` callers with a documented default-material conversion. Avoid gratuitous breaking changes to the public render/benchmark fixture APIs.
4. Clarify the lighting contract: point-light position/intensity, ambient contribution, attenuation convention, and view direction. Keep the Rust structs, uniform packing, and WESL declarations synchronized.
5. Add validation and deterministic unit tests for invalid materials/lights, default material mapping, stable material IDs, and GPU buffer layout.

**Exit:** material and light values have one explicit meaning at every CPU/GPU boundary, with stable IDs and no behavior changes for legacy callers unless deliberately opted into the new model.

### 13B — Reference BRDF and CPU/WGPU parity

1. Implement a documented direct-light BRDF using the surfel normal and view/light vectors. Start with energy-aware diffuse plus a microfacet specular lobe (GGX/Trowbridge-Reitz, Smith masking-shadowing, and Schlick Fresnel are the candidate baseline).
2. Use roughness and metallic parameters with clear numerical floors and finite-value handling. Metallic surfaces should not receive the same diffuse term as dielectrics.
3. Use the surfel tangent/bitangent frame for an anisotropic specular extension only after the isotropic model is stable. The basis must be orthonormal and robust for near-degenerate normals.
4. Keep a named legacy lighting path/reference during transition. Do not silently change the default appearance until reference captures and CPU/WGPU parity are reviewed.
5. Implement the same equations and parameter conventions in the CPU reference and native WGPU resolve shader. Test known normal/view/light configurations and compare rendered images within an explicit byte-error tolerance.

**Exit:** deterministic CPU and native-WGPU material renders agree within the declared tolerance across the reference fixtures, and the new model has a reproducible visual improvement without unacceptable frame-time or memory cost.

### 13C — Material and lighting reference scenes

Add isolated fixtures rather than relying only on the general teapot/field demo:
- Matte dielectric diffuse response under front, grazing, and back lighting.
- Polished dielectric and metallic spheres at several roughness values.
- A metallic/dielectric material boundary with shared geometry and coplanar ownership.
- Rotated surfels with tangent-frame variation to expose anisotropic response.
- Thin features, overlapping surfaces, and transparency regression scenes to ensure shading changes do not alter coverage/depth behavior.

Capture CPU, native WGPU, and difference images under fixed camera/light settings. Report image error, GPU stage timing, CPU frame timing, and any extra memory/buffer traffic.

### 13D — Optional effects, separately gated

Only after 13A–13C pass, evaluate independently:
- Roughness/metallic workflow improvements and material authoring ergonomics.
- Screen-space or surfel-neighborhood ambient occlusion.
- Soft shadows.
- Reflections / environment response.

Each effect must have its own opt-in switch, reference fixture, quality metric, and performance measurement. Do not bundle several effects into one visual change. Keep simple direct lighting available as a low-cost baseline.

## Guardrails

- Native WGPU surfels remain the production/default renderer.
- Keep CPU rendering as the deterministic image reference.
- Preserve Phase 11 coverage, depth ownership, single-front-layer transparency, and resize/shutdown stability.
- Keep legacy Pixel lighting and compatibility paths isolated; do not let Phase 13 alter them accidentally.
- Do not re-open Phase 12 proxy tuning unless a concrete regression is discovered.
- Do not start collider work (Phases 14–18), full scene/asset pipeline work (Phase 19), or large-scene streaming (Phase 20) as part of this phase.
- No CI workflows; local Windows validation is the source of test/build evidence.
- Avoid blanket warning suppressions and preserve the current warning-clean baseline.

## 13A source-flow map and current checkpoint

The existing material/color path is now mapped as follows:

1. Geometry creation assigns raw u32 material IDs to geometry Surfels in the implicit-field samplers and procedural fixtures.
2. The demo palette is the canonical conversion point. Its stable IDs 1–4 now resolve through an append-only MaterialTable; ID zero is the preserved pale default fallback. The legacy material_color adapter still returns RGBA for old callers.
3. Geometry-to-renderer conversions occur in main.rs field_scene_surfels and geometry_surfels_to_render, and in adaptive_surfel_renderer.rs procedural-scene fallback preparation. Each currently converts material_id to RGBA and constructs the unchanged public RenderSurfel.
4. Renderer-authored fixtures, smoke data, and Pixel adapters also construct RenderSurfel directly from RGBA. These remain legacy/default-material inputs.
5. CPU PreparedSurfel stores RGBA; shade_surfel consumes it directly. GPU GpuSurfel packs RGBA in its fifth vec4; the transform shader copies it into TransformedSurfel.color. Opaque and transparent resolve shaders both shade that color directly.
6. The Rust Uniforms record is 23 contiguous f32 values. The transform, raster, resolve, transparency-resolve, and clear WESL modules duplicate its declaration; current GPU surfel records are five vec4 lanes (80 bytes), transformed records six vec4 lanes (96 bytes).

**Implemented checkpoint:** MaterialId, validated Material, append-only MaterialTable, legacy RGBA conversion, a canonical procedural demo table, and finite/range validation for Light. `MaterialRenderSurfel` now carries stable IDs alongside geometry, and `resolve_material_surfel_records` resolves them into `ResolvedMaterialSurfel` records retaining base color, opacity, roughness, metallic, and specular. The old `resolve_material_surfels` remains a compatibility adapter to RGBA. Tests cover parameter rejection, compatibility conversion, stable IDs/fallback, retained material parameters, material storage alignment/offsets, and the light layout. Existing RenderSurfel and GPU layouts remain untouched.

**Remaining 13A integration:** procedural geometry adapters still call the RGBA compatibility resolver, so the new resolved records are not yet consumed by CPU preparation or native WGPU packing. Route those records through material-aware CPU preparation and a shared GPU material-table storage binding, with synchronized Rust/WESL layout and fallback tests. Only after that transport is complete should the BRDF interface be introduced. No lighting equations, render defaults, coverage, depth, or transparency behavior have changed.

## Next implementation task

Integrate `ResolvedMaterialSurfel` into the CPU reference (completed) and native WGPU packing (remaining). Prefer one shared GPU MaterialTable storage buffer plus stable per-surfel material IDs over duplicating material parameters per surfel. Keep `RenderSurfel` and its legacy RGBA conversion as a separate compatibility path.

## Phase 13A implementation contract

- `MaterialId(u32)` is an append-only index into `MaterialTable`; ID zero is reserved for the default white material. Unknown IDs resolve to that default through an explicit fallback method.
- `Material` is a validated 32-byte, 16-byte-aligned record (two WGSL `vec4<f32>` lanes): base-color RGB plus opacity, then roughness, metallic, specular, and zero padding.
- Base color is linear RGB using sRGB primaries. No implicit sRGB decoding occurs. Opacity, roughness, metallic, and specular are finite normalized values in [0, 1]. The BRDF will apply a numerical roughness floor separately.
- Invalid explicit material values are rejected. Legacy RGBA conversion rejects non-finite values, clamps finite channels to [0, 1], and maps to roughness 1, metallic 0, specular 0. Legacy channels retain their existing numeric interpretation; no gamma conversion is introduced.
- `Light` remains four contiguous `f32` values in position/intensity order. Its validation contract rejects non-finite positions and non-finite or negative intensity. Existing renderer callers remain source-compatible.
- Existing `RenderSurfel.color` and GPU surfel packing remain unchanged in this contract-only step. The renderer material-ID transport and material-table binding are the next 13A integration task; no BRDF or visual behavior changes are included here.
- Current legacy direct-light semantics remain: point-light position in world units, inverse-distance attenuation, ambient floor 0.18, diffuse scale 0.82, and current view-independent output. A view vector and radiometric light convention will be introduced with the explicitly selected 13B BRDF.
