# Phase 13 — Materials and Advanced Lighting

**Branch:** `phase/13-materials-advanced-lighting`  
**Base:** `main` at `73ac5723d344023ed1f4f92156b5cfa36d65a5d8`  
**Status:** 13A and 13B are implemented; the user reports the release qualification run completed successfully on the NVIDIA GTX 650. Five CPU/native-WGPU material views produced identical opaque coverage (IoU 1.0 in every view) and very small image-byte differences. The 13C binary compiles and runs. The user reran `cargo fmt --check` and `cargo test` successfully (103 passed, zero failed), then rebuilt and ran the release qualification binary without compiler warnings. The five-view GTX 650 run again produced exact CPU/GPU opaque coverage (IoU 1.0); visual capture inspection remains required before freezing the parity tolerance.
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

**Current 13B implementation checkpoint:** an opt-in isotropic GGX direct-light path is implemented on the CPU reference and native WGPU resolve paths. Perceptual roughness has a 0.045 floor and is squared for the GGX alpha parameter. Metallic suppresses diffuse energy and blends dielectric F0 (`0.04 * specular control`) toward base color. The existing engine light convention (`intensity / distance`, clamped to [0, 1]) is retained; no ambient term is added to GGX. `lighting=ggx` selects this path; `lighting=legacy` remains the default. GGX is restricted to fixed-density `surfel-cpu` and `surfel-gpu`; legacy Pixel and adaptive CPU modes reject it because they do not retain the full PBR material parameters. CPU unit tests cover front lighting, roughness response, metallic diffuse suppression, back-facing/invalid input, and a CPU render-path legacy-vs-GGX difference. Rust/WESL layout and shader-contract tests cover the new model flag and both resolve paths. The user reports the Windows build/test checks green.

The user successfully launched the Field Demo using both CPU and native WGPU with `lighting=ggx`; the WGPU app reached the configured 23 FPS cap and the CPU reference ran at approximately 2 FPS. An initial metallic regression assertion used a comparison point where the metallic specular highlight could legitimately exceed dielectric diffuse response; the fixture was corrected to test broad roughness. The user subsequently reported `cargo fmt --check` and `cargo test` green after pulling that correction. This confirms the 13B code/test state, but not rendered CPU/WGPU image parity. No quantitative byte-error tolerance has been approved. Tangent-frame anisotropy is deliberately deferred.

**Exit:** deterministic CPU and native-WGPU material renders agree within the declared tolerance across the reference fixtures, and the new model has a reproducible visual improvement without unacceptable frame-time or memory cost.

### 13C — Material and lighting reference scenes

**Implementation checkpoint:** `src/bin/material-qualification.rs` now builds an isolated PBR fixture rather than relying on the general Field Demo. It contains a five-sphere roughness sweep (matte, mid-rough, and polished dielectrics plus smooth and rough metals), a shared-geometry dielectric/metal split, a thin rounded strip, and an opaque/transparent overlap. Five fixed views exercise front, grazing, side, rotated, and back lighting. The same resolved material records/table feed `SurfelFrameRenderer` and native `GpuSurfelFrameRenderer`; both select opt-in GGX. The native renderer's new `try_new_profiled_materials` constructor enables timestamp queries when supported.

The binary writes CPU, native-WGPU, and difference PNGs plus `material-qualification.json`. It now also writes `material-qualification-review.png`: a half-resolution 5-row × 3-column contact sheet (rows: front, grazing, rotated, side, back; columns: CPU, GPU, difference). The individual captures remain full resolution. The JSON records the contact-sheet path and layout. A unit test checks the atlas dimensions, row/column placement, and preservation of distinct tile pixels. The report includes coverage IoU/recall/precision, mean and maximum byte error, overlapping-surface shading error, CPU frame time, GPU wall time including blocking readback, per-stage GPU timestamps when available, adapter information, material parameters, and estimated GPU buffer bytes. The user successfully ran the release binary on an NVIDIA GeForce GTX 650 (Vulkan, driver 475.14), with 399,859 source and prepared material surfels.

**User-reported result (commit `571a06d289fa66f39908bdb58da320bf72355218`):** all five views had identical opaque coverage: CPU/GPU opaque counts matched, IoU/recall/precision were 1.00000000. Maximum byte errors were 1 (front), 1 (grazing), 21 (rotated), 1 (side), and 0 (back). Differing byte counts were 4, 2, 11, 506, and 0 respectively. Mean shading-byte errors on overlap were 0.00003273, 0.00001636, 0.00038624, 0.00406015, and 0.00000000. Mean CPU frame times were 83.31, 83.67, 85.28, 82.41, and 78.79 ms. Mean native-GPU frame times including blocking readback were 27.38, 31.51, 41.77, 26.98, and 29.87 ms. Across the five views, mean frame time was 82.69 ms CPU versus 31.50 ms GPU (2.62x lower GPU wall time, including readback). GPU timestamp queries were supported. The latest rerun reported CPU preparation 79.82 ms and GPU initialization/material upload 1,056.84 ms. The reported GPU buffer estimate was 105,289,392 bytes (about 100.4 MiB). The five-view CPU wall-time means were 95.94, 85.61, 76.92, 76.88, and 76.66 ms; GPU wall-time means including blocking readback were 27.23, 31.98, 31.18, 44.63, and 26.95 ms. Across views this is 82.40 ms CPU versus 32.39 ms GPU, about 2.54x lower GPU wall time for this off-screen workload (not a presented-frame FPS claim).

No pass tolerance is hard-coded. The differences are numerically small, but visually inspect the captures before freezing an acceptance tolerance, especially the rotated view's 21-byte outlier and the side view's 506 one-byte channel differences. Object rotations exercise the existing tangent frames, but isotropic GGX does not consume tangent direction, so anisotropic response remains explicitly deferred.

Run after the new binary passes local validation:
```powershell
cargo run --release --bin material-qualification -- --width 1280 --height 720 --warmup-frames 3 --measure-frames 16 --output-dir results/phase13/material-qualification --commit-sha "$(git rev-parse HEAD)" --build-profile release
```

**Remaining 13C work:** inspect `material-qualification-review.png` first; open the full-resolution CPU/GPU/difference captures only where the contact sheet reveals a concern. The user has now confirmed formatting, all 103 tests, and the release qualification rebuild/run; no compiler warnings appeared in the supplied build output. Do not infer visual review from the JSON metrics alone. Keep GGX opt-in until those captures are checked and the byte-error tolerance is explicitly recorded.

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
4. CPU preparation stores stable MaterialId, base color/opacity, roughness, metallic, and specular in PreparedSurfel. `SurfelFrameRenderer::new_materials` exposes the same preparation path for deterministic off-screen qualification. The legacy lighting equation still uses base color and opacity; the opt-in GGX equation consumes the full PBR parameters.
5. Native GPU input records carry a u32 material index in a dedicated vec4 lane. One shared MaterialTable storage buffer is bound to opaque and transparent resolve passes. The transform stage carries the ID into TransformedSurfel; both resolve shaders fetch base color and opacity from the table. Legacy RenderSurfel records use the reserved `0xffffffff` sentinel and continue shading their packed RGBA directly.
6. Rust GPU input records are six vec4 lanes (96 bytes); transformed records are seven vec4 lanes (112 bytes). The Rust Material record remains two vec4 lanes (32 bytes). The transform, raster, opaque resolve, and transparency resolve WESL declarations are synchronized with those layouts.

**Implemented checkpoint:** validated Material/MaterialId/MaterialTable and Light contracts; canonical demo palette; stable-ID transport through scene adapters; material-aware CPU preparation; shared GPU material storage and lookup in opaque/transparent resolve; explicit legacy RGBA sentinel; and tests for validation, fallback, retained CPU parameters, GPU ID packing, and storage layouts. Existing RenderSurfel APIs and legacy lighting equations remain unchanged.

**13A status:** source-level adversarial review checked CPU/GPU ID transport, legacy sentinel behavior, buffer limits, and matching Rust/WESL strides. The user reported the 13A suite green, and later reported the complete `cargo fmt --check` / `cargo test` run green after the 13B fixes. The additional 13C binary and profiled constructor were committed after that run and require their own validation.

## Next implementation task

Inspect `material-qualification-review.png` and the JSON, then inspect any suspect full-resolution view captures, record the explicit image tolerance, and decide whether isotropic GGX is qualified. The latest user-reported validation is 103 passing tests, clean `cargo fmt --check`, and a successful release qualification run with no compiler warnings in the build output. Keep GGX opt-in; do not start anisotropy, AO, shadows, or reflections until this review is complete.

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
