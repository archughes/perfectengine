# Phase 13 — Materials and Advanced Lighting

**Branch:** `phase/13-materials-advanced-lighting`  
**Base:** `main` at `73ac5723d344023ed1f4f92156b5cfa36d65a5d8`  
**Status:** 13A contract implementation passed the user's local Windows test run. The initial 13B isotropic GGX implementation is now on this branch and awaits a fresh Windows build/test run and CPU/WGPU visual comparison.  
**Production renderer:** native WGPU oriented surfels remain the no-argument default. Phase 13 must not regress or silently replace this path.

## Goal

Introduce an explicit material model and a stable lighting contract that use oriented-surfel normals and tangent frames. Build a CPU reference and native-WGPU implementation with measured agreement before layering on expensive effects.

## Baseline facts

- `src/types/light.rs` currently defines one point light as `Light { x, y, z, intensity }`.
- `src/geometry/sampling.rs` defines geometry `Surfel { position, normal, radius, material_id }`. The procedural field sampler already preserves material IDs.
- `src/graphics/adaptive_surfel_renderer.rs` maps material IDs to RGBA through `material_color`; this is currently a palette, not a material system.
- `src/graphics/surfel_renderer.rs` defines the application-facing `RenderSurfel { position, normal, radius, color }`. Preparation derives a tangent and bitangent from the normal.
- The named CPU legacy equation is `shade_surfel` in `src/graphics/surfel_renderer.rs`; the opt-in material path calls the CPU GGX reference in `src/graphics/brdf.rs`.
- Native WGPU legacy and GGX shading are selected in the opaque and transparent resolve WESL shaders. Both resolve paths contain matching GGX/Smith/Schlick expressions; the legacy branch remains the default.
- `src/graphics/gpu_surfel_renderer.rs` packs surfels into six `vec4`-equivalent input fields and seven transformed fields. Its native-surfel-only `SurfelUniforms` is 112 bytes and mirrors the extended uniform declarations in transform, raster, opaque resolve, and transparent resolve. The legacy Pixel GPU renderer keeps its existing uniform layout.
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

1. Implemented the isotropic direct-light baseline: GGX/Trowbridge-Reitz distribution, separable Smith G1 masking-shadowing, Schlick Fresnel, and energy-reduced diffuse using surfel normal plus view/light vectors.
2. Use roughness and metallic parameters with clear numerical floors and finite-value handling. Metallic surfaces should not receive the same diffuse term as dielectrics.
3. Use the surfel tangent/bitangent frame for an anisotropic specular extension only after the isotropic model is stable. The basis must be orthonormal and robust for near-degenerate normals.
4. Keep a named legacy lighting path/reference during transition. Do not silently change the default appearance until reference captures and CPU/WGPU parity are reviewed.
5. Implement the same equations and parameter conventions in the CPU reference and native WGPU resolve shader. Test known normal/view/light configurations and compare rendered images within an explicit byte-error tolerance.

**Current 13B implementation checkpoint:** an opt-in isotropic GGX direct-light path is implemented on the CPU reference and native WGPU resolve paths. Perceptual roughness has a 0.045 floor and is squared for the GGX alpha parameter. Metallic suppresses diffuse energy and blends dielectric F0 (`0.04 * specular control`) toward base color. The existing engine light convention (`intensity / distance`, clamped to [0, 1]) is retained; no ambient term is added to GGX. `lighting=ggx` selects this path; `lighting=legacy` remains the default. GGX is currently restricted to fixed-density `surfel-cpu` and `surfel-gpu`; legacy Pixel and adaptive CPU modes reject it because they do not retain the full PBR material parameters. CPU unit tests cover front lighting, roughness response, metallic diffuse suppression, back-facing/invalid input, and a CPU render-path legacy-vs-GGX difference. Rust/WESL layout and shader-contract tests cover the new model flag and both resolve paths.

The user successfully launched the Field Demo using both CPU and native WGPU with `lighting=ggx`; the WGPU app reached the configured 23 FPS cap and the CPU reference ran at approximately 2 FPS. The subsequent full `cargo test` exposed missing test-only imports for `SurfelUniforms` and `LightingModel`; those imports and the unused palette-test variable are fixed. The next local run exposed a separate module-wiring error in both standalone benchmark binaries: each path-included production `surfel_renderer.rs` but did not declare its sibling `brdf.rs`. Both benchmark graphics module roots now include the shared `src/graphics/brdf.rs` implementation. The user must rerun `cargo fmt --check` and `cargo test` before calling 13B green. The reported formatter diff includes untouched helper files as well as Phase 13 files, so applying `cargo fmt` will be a repository-wide formatting pass, not just the new module declarations. CPU/WGPU visual parity has not yet been quantified. Tangent-frame anisotropy is deliberately deferred.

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

The material-aware source path is now:

1. Geometry creation assigns raw u32 material IDs to geometry Surfels in the implicit-field samplers and procedural fixtures.
2. The demo palette is the canonical conversion point. Its stable IDs 1–4 resolve through an append-only MaterialTable; ID zero is the configured pale fallback. Unknown IDs resolve to that fallback.
3. `main.rs` passes `MaterialRenderSurfel` records and the shared table through `Renderer::load_material_surfels`. The CPU oriented-surfel renderer and native WGPU renderer override this method; other renderers use the documented legacy RGBA adapter.
4. CPU preparation stores stable MaterialId, base color/opacity, roughness, metallic, and specular in PreparedSurfel. `SurfelFrameRenderer::new_materials` exposes the same preparation path for deterministic off-screen qualification. The current CPU lighting equation still uses only base color and opacity.
5. Native GPU input records carry a u32 material index in a dedicated vec4 lane. One shared MaterialTable storage buffer is bound to opaque and transparent resolve passes. The transform stage carries the ID into TransformedSurfel; both resolve shaders fetch base color and opacity from the table. Legacy RenderSurfel records use the reserved `0xffffffff` sentinel and continue shading their packed RGBA directly.
6. Rust GPU input records are six vec4 lanes (96 bytes); transformed records are seven vec4 lanes (112 bytes). The Rust Material record remains two vec4 lanes (32 bytes). The transform, raster, opaque resolve, and transparency resolve WESL declarations are synchronized with those layouts.

**Implemented checkpoint:** validated Material/MaterialId/MaterialTable and Light contracts; canonical demo palette; stable-ID transport through scene adapters; material-aware CPU preparation; shared GPU material storage and lookup in opaque/transparent resolve; explicit legacy RGBA sentinel; and tests for validation, fallback, retained CPU parameters, GPU ID packing, and storage layouts. Existing RenderSurfel APIs and legacy lighting equations remain unchanged.

**13A status:** source-level adversarial review checked CPU/GPU ID transport, legacy sentinel behavior, buffer limits, and matching Rust/WESL strides. The user subsequently reported the Windows test suite green before the 13B changes described below.

## Next implementation task

Run the new branch on Windows with `cargo fmt --check` and `cargo test`, then render the same material fixture under CPU and native WGPU using `lighting=ggx`. Compare the outputs and inspect matte dielectric, polished dielectric, metallic, grazing-light, and back-light cases. Record the measured tolerance and per-stage timings. Do not promote GGX to the default, start anisotropy, or add optional effects until parity and visual behavior are qualified.

## Phase 13A implementation contract

- `MaterialId(u32)` is an append-only index into `MaterialTable`; ID zero is reserved for the table's configured fallback material. Unknown IDs resolve to that fallback through an explicit method.
- `Material` is a validated 32-byte, 16-byte-aligned record (two WGSL `vec4<f32>` lanes): base-color RGB plus opacity, then roughness, metallic, specular, and zero padding.
- Base color is linear RGB using sRGB primaries. No implicit sRGB decoding occurs. Opacity, roughness, metallic, and specular are finite normalized values in [0, 1]. The BRDF will apply a numerical roughness floor separately.
- Invalid explicit material values are rejected. Legacy RGBA conversion rejects non-finite values, clamps finite channels to [0, 1], and maps to roughness 1, metallic 0, specular 0. Legacy channels retain their existing numeric interpretation; no gamma conversion is introduced.
- `Light` remains four contiguous `f32` values in position/intensity order. Its validation contract rejects non-finite positions and non-finite or negative intensity. Existing renderer callers remain source-compatible.
- Existing `RenderSurfel.color` remains source-compatible. GPU records now carry a material-ID lane and bind the shared MaterialTable; legacy records use a sentinel to retain their prior RGBA path.
- The opt-in GGX path uses camera position for the view vector, material roughness/metallic/specular, `alpha = max(roughness, 0.045)^2`, Smith G1, Schlick Fresnel, energy-reduced diffuse, and the retained intensity/distance attenuation convention. It adds no ambient contribution. `lighting=ggx` is experimental and is not the application default.
- Current legacy direct-light semantics remain: point-light position in world units, inverse-distance attenuation, ambient floor 0.18, diffuse scale 0.82, and current view-independent output.
- The opt-in GGX model intentionally retains the existing `intensity / distance` light convention, clamped to [0, 1]; it does not yet introduce a new radiometric light API.
