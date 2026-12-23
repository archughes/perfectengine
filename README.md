A non‑polygon‑based graphics engine written in Rust using SDL2 and WGPU.

After <a href="https://rust-lang.org/tools/install/">setting up your rust environment</a>
, just pull the code and run with: <br>
`cargo run --release`

## Surfel world

A procedural island with growing trees, seasons, weather and a day-night cycle, drawn by compute shaders without a single triangle:

`cargo run --release --bin world`

<img src="./docs/world/summer.jpg" alt="Morning in the glade: an oak, a ruin, lanterns and birches in light shafts">

The world is playable: you are Argent, a silver android swordswoman who can walk, fly, cut things with her sword and take tea in the glade. [WORLD.md](WORLD.md) has the controls, scenes, how it works and measurements.

## Original engine

Command line arguments to be used:
<ul>
    <li><b>gpu</b>: selects the legacy WGPU Pixel/WESL renderer</li>
    <li><b>cpu</b>: selects the legacy CPU Pixel renderer</li>
    <li><b>gpu-info</b>: prints GPU adapter, driver, and device limits</li>
    <li><b>surfel-demo</b>: runs the Phase 6 implicit-field and CPU oriented-surfel reference</li>
    <li><b>gpu-surfel-demo</b>: runs the native WGPU oriented-surfel renderer for the field demo</li>
    <li><b>teapot</b>: renders only the original textured teapot through the legacy Pixel/WESL renderer</li>
    <li><b>teapot-surfel</b>: renders the same MSH node set as oriented surfels</li>
    <li><b>fullscreen</b>: runs in fullscreen mode</li>
    <li><b>framerate</b>: shows framerate in the command line</li>
    <li><b>fps=[limit]</b>: caps the frame rate (default 60)</li>
    <li><b>w=[width]</b>: sets the width</li>
    <li><b>h=[height]</b>: sets the height</li>
</ul>

You can use any or a combination of these arguments with space between them like this:
`cargo run --release -- [argument1] [argument2]`

<br>
The main feature is that this engine does not render based on polygon calculations, but rather it uses a 2D pixel concept that has 3D properties. It's like using "2D voxels" but more akin with splatting. No rasterization is done, pixels just overlap. Also ray tracing is added as a layer on top. This project is built using the Rust language, WGPU library and SDL2. All GPU calculations are done in shaders.
<br>

<br>
The native oriented-surfel path now carries explicit surface normals into its lighting pipeline, enabling angle-aware shading from the camera and light geometry.
<br>
<br>
Phase 12 is investigating adaptive surfel density and conservative visibility using a separate hierarchy; the fixed-density renderer remains the reference until visual and end-to-end performance gates pass.
<br>
<br>

<img src="./frame-6.png" alt="Screenshot">

<b>Note</b>: On any platform if you just run the code you get the realtime demo. Here are the controls that are used in the realtime demo video:

<ul>
  <li><b>Mouse left drag</b>: object rotation</li>
  <li><b>Mouse right drag</b>: moves light</li>
  <li><b>Mouse wheel</b>: light intensity</li>
  <li><b>Mouse middle + Left Ctrl drag</b>: light rotation</li>
</ul>

<br>
<b>Realtime Demo</b>: https://youtu.be/VMSdGRFzYos?si=qGbDUhvOCmdBPphA

<br>
Also check out this isometric showcase: https://youtu.be/MyKXAUFCHoA?si=vPBwPF8KVLOi6twR

<br>
Also with fake reflections: https://youtu.be/VMSdGRFzYos?si=jsUWTZPnysYkRlTs


<br>
<br>
The documentations is not ready yet but the code base is pretty much short and self-documented. So I hope you enjoy the code.

<br>
<br>
<b>For better communication</b>, here's the invite link to perfectengine's Discord server. I'm available for questions and discussions there.
https://discord.gg/fuWVf3Bdmc

<br>
<br>
I'm looking forward to seeing and sharing your demos, as well as having your contributions in this project. Many thanks.


## Phase 6 field-generated surfel application path

Run the consolidated compile/test/release-build batch in Windows PowerShell with:

```powershell
.\\scripts\\validate-phase6.ps1
```



The field-generated scene is available as an opt-in demo:

```powershell
cargo run --release -- surfel-demo
```

This opens the direct CPU oriented-surfel reference renderer. It projects each surfel as a screen-space disk/ellipse, uses surfel normals for diffuse lighting, and preserves per-material color.

To render the same sampled geometry through the existing WGPU renderer:

```powershell
cargo run --release -- gpu surfel-demo gpu-info framerate
```

That compatibility route converts surfels through the calibrated Phase 3 Pixel adapter. It retains the existing screen-aligned square-splat behavior and discards normals; it is not the native WGPU oriented-surfel renderer.

For a direct comparison against the original teapot render, launch:

```powershell
cargo run --release -- teapot framerate
cargo run --release -- teapot-surfel framerate
cargo run --release -- cpu teapot framerate
```

Both modes read the same `mesh_output.msh`, preserve its node positions and point count, use the same initial mesh rotation and application camera, and keep the original texture colors. The default `teapot` uses WGPU while `teapot-surfel` is the CPU reference path; use `cpu teapot` for a same-backend frame-time comparison. The surfel mode derives vertex normals from the MSH triangle/quad elements and renders an approximately equal-area disk for each original 2x2 Pixel sample at the default camera. It uses the original distance-only lighting for a fair appearance comparison; the implicit-field demo continues to use normal-based diffuse lighting. Tangent frames are prepared once at load time rather than rebuilt every frame.

The original full application remains available with the existing command:

```powershell
cargo run --release -- gpu
```

The field-generated demo combines sphere, rounded-box, capsule, union, and subtraction operations. Sampling is bounded by a 350,000-surfel budget and a 2,000,000-cell budget. Startup output reports build time, surfel count, per-material counts, visited cells, maximum retained cell diagonal, and maximum surface residual.

## GPU shader language

GPU shader sources are authored as **WESL** (`.wesl`) under `src/graphics/`. WESL is a WGSL-compatible extension that adds shader-module imports and conditional translation. The build script links each entry shader into WGSL during Cargo's build; `wgpu` receives the generated WGSL through `include_wesl!`.

- Edit the `.wesl` source files, not generated artifacts.
- WESL compilation runs automatically through `build.rs` during `cargo check` / `cargo build`.
- The current migration preserves shader logic; shared shader modules and conditional variants can be introduced in follow-up work.
- WESL reference: https://wesl-lang.dev/

## Incremental builds and cleanup

Cargo incremental compilation is enabled for development and optimized release builds. The release profile keeps incremental compiler state under `target/`, which can make repeated `cargo run --release` builds faster after source changes, at the cost of additional disk space.

WESL's build script registers the source modules used by each shader with Cargo. When those shader inputs are unchanged, Cargo skips the WESL build script and reuses the generated shader artifacts.

On Windows PowerShell, inspect and optionally remove this repository's generated build artifacts:

```powershell
.\scripts\clean.ps1 -DryRun
.\scripts\clean.ps1
```

The script reports the size of `target/` and asks before deleting it. Use `.\scripts\clean.ps1 -Force` to skip the prompt. Cleaning removes compiled binaries, dependency build outputs, generated WESL artifacts, and incremental compiler caches for this repository. It does not delete source files, `Cargo.lock`, or the global Cargo download cache.



## Development roadmap

Phases 0–3 established the engine and legacy renderer foundations. The original Phase 4 (Rapier/collider integration) and Phase 5 (procedural systems) were intentionally skipped; neither is a prerequisite for the current roadmap. Phases 6–10 are complete and merged to `main`, with native WGPU oriented surfels now the default renderer.

The forward plan is maintained in **[ROADMAP.md](ROADMAP.md)**. It covers:

- **Phases 11–13:** renderer stabilization and visual coverage, adaptive surfel density/visibility, and materials/advanced lighting.
- **Phases 14–18:** a separately gated custom surfel-collider research and implementation program, benchmarked against a current Rapier baseline. The decision may be custom, hybrid, or NO-GO; replacing Rapier is not assumed.
- **Phase 19:** full scene and asset pipeline.
- **Phase 20:** large-scene scalability, streaming, spatial partitioning, and coordinated render/collision LOD.

The Phase 6–10 documents below remain the historical implementation and qualification records. Phase 11 visual qualification is complete; Phase 12 adaptive surfel density and visibility is in progress.


## Live scene and fixture viewer

Launch the interactive app directly:

~~~powershell
cargo run --release --bin perfectengine
~~~

The top-left overlay shows the current FPS by default and includes a scene dropdown. Click the scene field to open it, click an entry to replace the live scene, and use the mouse wheel while the list is open to scroll through the options. The menu includes the original default scene, teapot and cube, individual implicit-field objects, and the Phase 11 geometry/render fixtures.

The four renderer modes remain selectable independently:

~~~powershell
cargo run --release --bin perfectengine -- renderer=surfel-gpu
cargo run --release --bin perfectengine -- renderer=surfel-cpu
cargo run --release --bin perfectengine -- renderer=legacy-gpu
cargo run --release --bin perfectengine -- renderer=legacy-cpu
~~~

## Phase 7 renderer qualification

Run the deterministic image-quality and CPU/GPU baseline suite on the target Windows machine:

    .\scripts\qualify-phase7.ps1

See PHASE_7_PLAN.md and BENCHMARKING.md for fixture coverage, metrics, local artifact paths, and interpretation. This phase measures and qualifies the CPU reference path; it does not implement native WGPU surfels or change the default renderer.


## Phase 8 native WGPU oriented-surfels

The native GPU path consumes oriented surfel records directly; it is separate from the legacy Pixel adapter and the CPU reference:

```powershell
cargo run --release -- gpu-surfel-demo gpu-info framerate
```

Run the Phase 8 parity and lifecycle qualification on Windows with:

```powershell
.\scripts\qualify-phase8.ps1
```

The runner compares native WGPU frames with the CPU oriented-surfel renderer on the four Phase 7 analytic fixtures and checks an empty scene, a 350,000-surfel batched scene, repeat-frame determinism, and resize. It writes a compact report and local captures under `results/phase8`. GPU frame times include blocking readback and are not device execution timestamps. See `PHASE_8_PLAN.md` for scope and evidence limits.

## Phase 9 renderer optimization

Phase 9 uses GPU timestamp queries (when supported), a per-batch vs grouped-dispatch A/B, analytic fixture and teapot parity captures, and a repeated same-input hidden-window matrix comparing CPU Pixel, legacy WGPU Pixel, and native WGPU surfels.

Run the full Windows suite:

```powershell
.\scripts\qualify-phase9.ps1
```

Defaults are 30 warmup frames, 120 measured frames, and two matrix repetitions. It records the 350,000-sample high-overlap 1280x720 p95 gate and checks other representative configurations for regressions, and estimates static/per-frame input upload volume for both GPU paths. Use `-Skip1080p` to omit the optional 1920x1080 analytic and hidden-window probes; `-SkipWindowMatrix` produces partial profiles and cannot pass the Phase 9 performance gate. Results remain local under `results/phase9`; see `PHASE_9_PLAN.md` and `BENCHMARKING.md`. No default-renderer change is made in Phase 9.

## Phase 10 renderer selection and adoption decision

The application exposes four renderer modes independently of the selected scene. The native WGPU oriented-surfel mode is now the no-argument default. The legacy WGPU Pixel/WESL and both CPU modes remain selectable.

```powershell
# The default; equivalent to renderer=surfel-gpu
cargo run --release --

# Explicit renderer choices
cargo run --release -- renderer=legacy-gpu
cargo run --release -- renderer=legacy-cpu
cargo run --release -- renderer=surfel-cpu
cargo run --release -- renderer=surfel-gpu

# Select a renderer independently of the scene
cargo run --release -- renderer=surfel-gpu surfel-demo
cargo run --release -- renderer=legacy-cpu surfel-demo
cargo run --release -- renderer=surfel-gpu teapot
cargo run --release -- renderer=surfel-cpu teapot
```

The historical aliases remain available: `gpu`, `cpu`, `surfel-demo`, `gpu-surfel-demo`, `teapot`, and `teapot-surfel`. Do not combine `renderer=...` with the legacy `gpu` or `cpu` backend switch.

If WGPU adapter/device creation or required limits fail, legacy WGPU falls back to legacy CPU Pixel, while native WGPU surfels fall back to the CPU oriented-surfel reference. The console reports the reason and fallback mode. The surfel path uses actual sampled normals for the field demo and element-derived normals for MSH teapot data; normal-free Pixel records are adapted as front-facing surfels. All renderer modes retain the last valid target if a resize cannot allocate its replacement texture or exceeds adapter limits; transient zero-sized minimized-window events are ignored.

Run the Phase 10 target build, tests, and four-mode render/resize/shutdown smoke suite:

```powershell
.\scripts\qualify-phase10.ps1
```

The script checks the WGPU paths on the current target by default, then deliberately forces and verifies both GPU-to-CPU fallback mappings. Use `-AllowGpuFallback` only on hardware where native WGPU is unavailable; the forced-fallback cases still run independently.

**Adoption decision: GO.** Native WGPU oriented surfels are the no-argument application default. Phase 9 passed its repeated numerical performance matrix, and the Phase 10 Windows GTX 650/Vulkan suite passed all-target tests, release build, all four renderer modes, resize/shutdown checks, and both forced GPU-to-CPU fallback paths. An 800x600 application comparison at 383,941 samples reported 30 ms / 33 FPS in legacy WGPU and 23 ms / 43 FPS in native WGPU surfels; the native lighting was also judged visually better. This single-run observation supplements the repeated Phase 9 results. Manual Phase 8/9 PNG review and full mouse camera/light/ordinary-resize checks remain post-merge follow-ups, not blockers to the approved target adoption. Use `renderer=legacy-gpu` or `gpu` to select the legacy WGPU path. See `RENDERER_DECISION.md` for details.


## Phase 11 renderer stabilization — visually qualified

The Phase 11 branch adds eighteen deterministic CPU/native-WGPU fixture comparisons across eight camera/light views (144 per-view comparisons), including hard edges, thin geometry, open concavity, closed cavities, an enclosed channel, overlapping/depth layers, scale sweep, small detail, multi-material lighting, hierarchical procedural objects, coplanar ownership, and single-front-layer transparency.

The user reports all Phase 11 captures have been visually inspected and verified on Windows 10 build 19045 with an NVIDIA GeForce GTX 650 / Vulkan. Reported minimum IoU, CPU recall, and GPU precision are 1.0000; contour p95 is 0.00 px. Maximum byte error is 16 and maximum shading error is 0.0019, both on small-detail; the thin-limit slab's coverage p95 is 0.0268 and within target.

Transparency remains limited to one frontmost translucent layer per pixel. The expanded report excerpt did not include the full all-target test/build/smoke console, so it is not used to claim those checks were rerun at the final branch head. See PHASE_11_REVIEW.md and results/phase11/IMPLEMENTATION_STATUS.md.

## Phase 12 adaptive surfel density and visibility — in progress

The opt-in geometry::visibility prototype builds a deterministic hierarchy over an immutable surfel snapshot. It uses conservative support spheres to reject fully offscreen or behind-near-plane clusters, and only collapses a cluster when projected size, material uniformity, normal coherence, and silhouette guards all pass. Output order remains stable. The production CPU and WGPU renderers are not modified or switched to this selector.

Run the test suite and selector-only CPU benchmark on Windows PowerShell:

~~~powershell
.\scripts\benchmark-phase12-visibility.ps1
.\scripts\benchmark-phase12-visibility.ps1 -Shape sphere
.\scripts\benchmark-phase12-visibility.ps1 -Shape rounded-box
.\scripts\benchmark-phase12-visibility.ps1 -Shape capsule
~~~

The benchmark reports sampler and hierarchy build time, visible fixed-density count, adaptive selected count, cull/collapse statistics, and query time across eight object orientations. It does not measure image error, temporal popping, GPU upload cost, or full frame time. The fixed-density Phase 11 path remains the reference and fallback until those gates pass. See PHASE_12_PLAN.md and PHASE_12_IMPLEMENTATION_STATUS.md.
