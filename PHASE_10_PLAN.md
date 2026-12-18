# Phase 10 — Application Adoption and Renderer Decision

**Status:** GO — native WGPU oriented surfels promoted to the default renderer; GTX 650/Vulkan target qualification passed; remaining manual review is non-blocking follow-up  
**Dependency:** Phase 7 qualification, Phase 8 native WGPU path, and Phase 9 performance report  
**Branch:** `phase/10-renderer-adoption`  
**Base:** `main` (consolidated Phase 6–10 renderer stack)

## Goal

Integrate the native oriented-surfel renderer cleanly into the application and make an explicit, evidence-based decision about whether it should replace the legacy renderer as the default.

This phase is a decision gate, not a commitment to replace the original renderer. The decision is GO: native WGPU oriented surfels are the application default. Legacy WGPU Pixel/WESL and both CPU paths remain selectable.

## 1. Application integration

The application now routes scene creation through a shared renderer-selection boundary. All four implementation paths are selectable:

- `legacy-gpu`: existing WGPU Pixel/WESL renderer.
- `legacy-cpu`: existing CPU Pixel renderer.
- `surfel-cpu`: direct CPU oriented-surfel reference renderer.
- `surfel-gpu`: native WGPU oriented-surfel renderer.

The selection is independent of the scene. The default scene, field demo, and teapot can be rendered through the selected mode. The old scene aliases remain recognized.

WGPU construction is now fallible for both GPU renderers. Adapter selection, device creation, framebuffer/dispatch limits, compute workgroup requirements, storage-binding limits, and output texture creation return an explanatory error while preserving ownership of the SDL canvas. The application deterministically falls back to the corresponding CPU renderer:

- Legacy WGPU Pixel/WESL → legacy CPU Pixel.
- Native WGPU surfels → CPU oriented-surfel reference.

The normal legacy launch still selects legacy WGPU Pixel/WESL. The native WGPU path still uses the existing compute/readback-to-SDL-texture architecture; it does not require a new WGPU presentation surface. All four renderer resize paths now create the replacement SDL texture before mutating their active framebuffer, report allocation/adapter-limit failures, and retain the prior valid target. Zero-sized minimized-window events are ignored.

The MSH teapot surfel path uses normals derived from mesh surface elements. The field demo uses its sampled normals. When normal-free legacy Pixel records are deliberately passed through a surfel renderer, they are adapted as front-facing (+Z) surfels; that compatibility conversion is not described as mesh-derived orientation.

## 2. User-facing mode selection

Use the explicit selector:

```powershell
cargo run --release -- renderer=legacy-gpu
cargo run --release -- renderer=legacy-cpu
cargo run --release -- renderer=surfel-cpu
cargo run --release -- renderer=surfel-gpu
```

A scene can be selected independently:

```powershell
cargo run --release -- renderer=surfel-gpu surfel-demo
cargo run --release -- renderer=legacy-cpu surfel-demo
cargo run --release -- renderer=surfel-gpu teapot
cargo run --release -- renderer=surfel-cpu teapot
```

The historical `gpu`, `cpu`, `surfel-demo`, `gpu-surfel-demo`, `teapot`, and `teapot-surfel` aliases remain supported. The explicit `renderer=...` selector cannot be mixed with the legacy `gpu` or `cpu` backend switches; ambiguous choices fail early with a message.

If WGPU initialization is unsupported, the application prints both the failure reason and the matching CPU fallback. It does not silently present a CPU path as GPU.

## 3. Target smoke harness

`scripts/qualify-phase10.ps1` runs:

1. `cargo test --all-targets`.
2. Release build of the interactive application.
3. One small deterministic launch/render/resize/shutdown run for each of the four renderer modes.
4. Two additional forced-fallback runs: legacy WGPU → legacy CPU Pixel and native WGPU surfels → CPU oriented surfels.
5. Output checks for the requested resize, expected completed frame count, actual fallback mode, clean shutdown, and absence of any rejected resize/allocation warning.
6. By default, a failure if either GPU-selected mode falls back during its normal native-GPU run. `-AllowGpuFallback` is available only when explicitly validating operation on hardware without usable WGPU; the forced fallback runs still execute in either case.

The smoke scene avoids repository mesh assets and the large default scene so each renderer can be tested independently. This automated suite does not replace interactive mouse/camera/light testing.

## 4. Adoption decision

### Decision — GO: native WGPU surfels are the default

Use native WGPU oriented surfels by default. Keep legacy WGPU Pixel/WESL, legacy CPU Pixel, and CPU oriented surfels available through their explicit selectors and historical aliases.

Phase 9's user-confirmed GTX 650/Vulkan numerical performance gate passed. Its primary high-overlap 350,000-sample 1280x720 p95 target was met across the two paired runs, and no other core configuration exceeded the 5% regression limit. The hidden-window report and all exact paired values remain local under `results/phase9/REPORT.md`.

The 325,133-surfel teapot comparison reported 25.418 ms mean / 26.336 ms p95 native-GPU wall time including readback, against 86.216 ms mean / 100.601 ms p95 for the CPU oriented-surfel reference. Mask IoU was 0.99998354, CPU recall 0.99998354, GPU precision 1.00000000, mean byte error 0.00036615, and mean overlapping-shading error 0.00181646. Maximum byte error was 255 and is retained in the evidence.

Native GPU setup measured 292.986 ms initialization and 126.956 ms teapot geometry upload. Estimated GPU buffer footprint was 64,903,408 bytes (about 61.9 MiB); this is a source-layout estimate, not resident-memory telemetry. The grouped-pass 350k A/B was output-identical and improved p95 by 3.6697% compared with per-batch passes. That modest A/B is separate from the passed native-versus-legacy window-matrix gate.

An initial integrated application comparison is now available: at 800x600 and 383,941 samples, the user reported 30 ms / 33 FPS in legacy WGPU and 23 ms / 43 FPS in native WGPU surfels, with the native lighting judged visually better. Treat this as a single-run observation, not a replacement for the repeated Phase 9 benchmark.

The user has approved the adoption GO based on the Phase 9 repeated numerical qualification, successful Phase 10 target tests and four-mode/fallback smoke suite, and the positive integrated application comparison. At 800x600 and 383,941 samples, native surfels reported 23 ms / 43 FPS versus 30 ms / 33 FPS for legacy WGPU, and the user judged the native lighting better.

The planned manual Phase 8/9 PNG review and full mouse camera/light/ordinary-resize check remain useful post-merge follow-ups, but they are not blockers to this adoption decision. No Phase 7/8 quality threshold is weakened, and no cross-adapter performance claim is made.



### Initial integrated application comparison

A user-run side-by-side launch at 800x600 reported the same 383,941 samples in both GPU modes:

| Renderer | Reported frame time | Reported frame rate |
|---|---:|---:|
| Legacy WGPU Pixel/WESL | 30 ms | 33 FPS |
| Native WGPU oriented surfels | 23 ms | 43 FPS |

This is an initial application-level observation, not a repeated controlled benchmark: it corresponds to about 23% lower reported frame time and 30% higher reported throughput for the native surfel path. The user also reports that the changed lighting looks better. This is useful positive feedback, but it does not replace the Phase 9 performance matrix or the planned manual capture review and camera/light/resize checks.

## 5. Supported hardware, comparison, and limits

The completed numerical and Phase 10 application evidence identifies one target adapter: NVIDIA GeForce GTX 650 (vendor/device 0x10de/0x0fc6), Vulkan, NVIDIA driver 475.14, with timestamp-query support. Phase 10's all-target tests, release build, all four renderer smoke runs, resize checks, clean shutdown checks, and both forced CPU-fallback runs passed on this Windows target. Native GPU modes ran without fallback. This does not establish universal Vulkan-adapter compatibility or cross-vendor performance.

See `RENDERER_DECISION.md` for the mode comparison, teapot metrics, startup and memory estimates, fallback behavior, and decision rationale. See README Phase 10 instructions for commands and the smoke script.

## Acceptance status

- [x] Add independent selection for legacy CPU Pixel, legacy WGPU Pixel, CPU oriented-surfel, and native WGPU oriented-surfel.
- [x] Promote native WGPU oriented surfels as the no-argument application default while preserving legacy aliases and explicit renderer selection.
- [x] Implement deterministic matching CPU fallback paths for WGPU initialization and required-limit failures; add unit coverage for the fallback mapping.
- [x] Add parser unit tests for all four modes, historical aliases, explicit selector precedence, and ambiguous input rejection.
- [x] Add deterministic forced-fallback smoke mode and runner checks for both GPU-to-CPU mappings.
- [x] Make all four renderer resize paths retain the last valid target if SDL texture creation or adapter validation rejects a resize.
- [x] Document the mode comparison, hardware evidence, limitations, fallback behavior, and GO adoption decision.
- [x] Retain legacy renderers as selectable modes and CPU fallbacks.
- [x] Run `scripts/qualify-phase10.ps1` successfully on the Windows GTX 650/Vulkan target (all-target tests, release build, four renderer modes, resize, shutdown, and both forced fallback mappings).
- [ ] Follow up with manual ordinary interactive rendering, camera controls, light controls, and window resizing in legacy and native GPU modes (non-blocking after target qualification).
- [ ] Follow up with manual review of retained Phase 8/9 PNG captures (non-blocking after target qualification).

## Out of scope

- Removing the legacy renderer.
- New engine features unrelated to renderer integration.
- Rapier/collider work or procedural systems.

## Exit deliverable

A production-integrated, selectable renderer set with native WGPU oriented surfels as the default, legacy implementations preserved, and remaining manual image/control review tracked as post-merge follow-up.
