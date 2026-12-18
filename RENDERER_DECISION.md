# Renderer Adoption Decision — Phase 10

**Decision date:** 2026-12-17  
**Decision:** GO — native WGPU oriented surfels are the application default. Legacy WGPU Pixel/WESL and both CPU renderers remain selectable.  
**Target evidence:** NVIDIA GeForce GTX 650, Vulkan, NVIDIA driver 475.14

## Decision summary

The Phase 9 numerical performance gate passed on the target GTX 650. The hidden-window comparison met the predeclared native-versus-legacy requirement on high-overlap, 350,000 samples, 1280x720, and no other core configuration exceeded the 5% regression limit. Exact paired percentages and per-run timings are retained in the local `results/phase9/REPORT.md`.

That evidence is sufficient for a GO on promoting native WGPU surfels as the default on the qualified target. The Phase 10 Windows target qualification passed all-target tests, release build, four renderer modes, resize, clean shutdown, and both forced GPU-to-CPU fallback mappings on the GTX 650/Vulkan adapter. A user-run application comparison at 800x600 reported 30 ms / 33 FPS for legacy WGPU and 23 ms / 43 FPS for native WGPU surfels at the same 383,941 samples; the user also judged the native lighting better. This single-run observation supplements rather than replaces the repeated Phase 9 benchmark. Manual camera/light controls, ordinary interactive resizing, and Phase 8/9 PNG review remain post-merge follow-ups, not blockers to the user's adoption decision.

## Renderer modes

| CLI selection | Renderer | Geometry behavior | Hardware evidence / fallback |
|---|---|---|---|
| `renderer=legacy-gpu` | Legacy WGPU Pixel/WESL | Original Pixel pipeline and application scene | Explicit legacy option; falls back to legacy CPU Pixel if WGPU initialization or required limits fail |
| `renderer=legacy-cpu` | Legacy CPU Pixel | Original Pixel pipeline on CPU | CPU-only |
| `renderer=surfel-cpu` | CPU oriented-surfel reference | Direct tangent-frame surfels; MSH teapot uses element-derived normals | CPU-only reference path |
| `renderer=surfel-gpu` | Native WGPU oriented surfels | Direct oriented-surfel buffers and native compute stages | **Application default**; numerically qualified on GTX 650/Vulkan; falls back to CPU oriented surfels if WGPU adapter/device/limits are unavailable |

The generic legacy Pixel scene does not contain surface normals. When routed through a surfel mode, those Pixel records are adapted as front-facing (+Z) surfels. The field demo supplies sampled normals directly; the MSH teapot path derives normals from its surface elements. The legacy Pixel compatibility route is not described as a native oriented-surfel renderer.

## Target measurements

### Initial integrated application comparison

The user ran both GPU renderer modes in the integrated application at 800x600. Both reported 383,941 samples:

| Renderer | Reported frame time | Reported frame rate |
|---|---:|---:|
| Legacy WGPU Pixel/WESL | 30 ms | 33 FPS |
| Native WGPU oriented surfels | 23 ms | 43 FPS |

The native path therefore showed about 23% lower reported frame time and 30% higher reported throughput in this observation. The user also reported that the changed lighting looks better. These are single-run application observations, not a statistical benchmark and not a substitute for the Phase 9 repeated hidden-window matrix. Full interaction and image-review checks remain outstanding.

### Native WGPU teapot comparison

The 325,133-node MSH teapot capture reported:

| Metric | CPU oriented-surfel reference | Native WGPU oriented surfels |
|---|---:|---:|
| Mean frame time | 86.216 ms | 25.418 ms including readback |
| p95 frame time | 100.601 ms | 26.336 ms including readback |

Image comparison metrics were mask IoU 0.99998354, CPU-reference recall 0.99998354, GPU precision 1.00000000, mean absolute byte error 0.00036615, and mean overlapping-shading byte error 0.00181646. Maximum byte error was 255; it remains visible in the raw comparison rather than being omitted. The contour comparison reported mean 0.000528 px, p95 0 px, and maximum 1 px.

These are CPU-reference versus native-GPU teapot measurements. They include GPU readback and are not, by themselves, a direct comparison against the legacy WGPU Pixel path.

### Native GPU setup and memory

The teapot capture measured 292.986 ms GPU initialization and 126.956 ms surfel upload. Its estimated GPU buffer footprint was 64,903,408 bytes (about 61.9 MiB). The footprint is derived from declared source layouts, not driver-reported resident memory.

### Grouped-dispatch A/B

At 350,000 surfels across six batches, grouped passes produced byte-identical output, preserved empty-scene transparency and resize behavior, and improved p95 wall time by 3.6697% versus the per-batch command stream. This is a modest pass-encoding improvement, separate from the primary native-versus-legacy matrix gate.

### Supported hardware

The completed numerical and application qualification used one identified adapter: NVIDIA GeForce GTX 650 over Vulkan, driver 475.14, with timestamp queries available. The Phase 10 suite passed all-target tests, release build, four integrated renderer-mode smoke runs, resize, clean shutdown, and both forced CPU-fallback mappings; both GPU modes initialized natively without fallback. This does not establish support or performance on every Vulkan adapter or driver.

## Fallback behavior

WGPU initialization now has a fallible path. If adapter selection, device creation, framebuffer/dispatch limits, required workgroup sizes, storage binding count, or SDL output texture creation cannot be satisfied, the constructor returns the still-owned SDL canvas and an explanatory error.

- Legacy WGPU Pixel/WESL falls back to legacy CPU Pixel.
- Native WGPU oriented surfels fall back to the CPU oriented-surfel renderer.
- The selected mode and fallback reason are printed to the console.
- CPU-selected modes do not attempt WGPU initialization.
- The original no-argument launch now selects native WGPU oriented surfels; `gpu` and `renderer=legacy-gpu` remain available for the legacy WGPU path.
- All four modes preserve their last valid render target when SDL texture reallocation or GPU adapter limits reject a resize; zero-sized minimized-window events are ignored.

## Outstanding validation

1. Review the Phase 8/9 PNG captures manually. They remain in the local `results/phase9/quality` tree and were not committed.
2. Confirm mouse camera/light interaction and ordinary interactive resize behavior in the integrated application. The automated four-frame smoke confirms renderer startup, rendering, resize, and shutdown but does not exercise these controls.

These checks remain valuable post-merge follow-ups, but do not block the approved adoption decision. Native WGPU oriented surfels are the default on the qualified target; the legacy CPU and GPU implementations remain selectable, and CPU oriented surfels remain the deterministic native-surfel fallback. No numerical threshold has been relaxed and no unsupported cross-adapter speed or quality claim is made.
