A non‑polygon‑based graphics engine written in Rust using SDL2 and WGPU.

After <a href="https://rust-lang.org/tools/install/">setting up your rust environment</a>
, just pull the code and run with: <br>
`cargo run --release`

Command line arguments to be used:
<ul>
    <li><b>gpu</b>: runs in GPU mode (enabled by default)</li>
    <li><b>cpu</b>: runs in CPU mode</li>
    <li><b>gpu-info</b>: prints GPU adapter, driver, and device limits</li>
    <li><b>fullscreen</b>: runs in fullscreen mode</li>
    <li><b>framerate</b>: shows framerate in the command line</li>
    <li><b>w=[width]</b>: sets the width</li>
    <li><b>h=[height]</b>: sets the height</li>
</ul>

You can use any or a combination of these arguments with space between them like this:
`cargo run --release -- [argument1] [argument2]`

<br>
The main feature is that this engine does not render based on polygon calculations, but rather it uses a 2D pixel concept that has 3D properties. It's like using "2D voxels" but more akin with splatting. No rasterization is done, pixels just overlap. Also ray tracing is added as a layer on top. This project is built using the Rust language, WGPU library and SDL2. All GPU calculations are done in shaders.
<br>

<br>
The next step will be to detect the surface angle based on the 3D position of the pixels around a pixel and then use it to detect and then use the reflection factor based on the angle of the camera and the light source to the surface.
<br>
<br>
Another next step will be implementing dynamic level of details by not rendering the pixels that are fully overlaped given depth and angle.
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

