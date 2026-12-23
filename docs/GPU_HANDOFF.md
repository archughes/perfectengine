# Handoff: 60 fps on the GTX 650

For a Claude Code worker on the owner's Windows computer. Start with:

> Read docs/GPU_HANDOFF.md and carry it out.

## Goal

1. **First:** `cargo run --release --bin world` opens and stays open on the NVIDIA GeForce GTX 650 (Vulkan, driver 475.14).
2. **Main goal:** 60 fps (16.7 ms) at 960x540 with `preset=low`, without changing a single pixel.
3. **Fallback:** after about three rounds of bit-equal work, reach 60 fps with quality settings, in the Escape menu and in `.env`. Go for 120 if there is room.

Tell the owner what is realistic as soon as you have numbers. This card is from 2012: 384 cores, 1 or 2 GB of memory. It may well need the fallback.

## State of things

- Branch `claude/kind-ride-nz8wek`. Work on your own branch from there, for example `perf/gtx-650`.
- Everything in `src/world/` was developed on a *software* GPU. No real GPU has run it to the end, so distrust every timing in WORLD.md.
- The owner's first start built fine, then ended with "Acquiring a texture failed with a generic error". In WGPU 26 only a **lost device** is reported that way; any other error prints its details. The likely cause, not proven, is Windows resetting a GPU that was busy for about two seconds (TDR): the whole first frame was one submission.
- The answer to that, untested on your card:
  - each stage is submitted on its own (`split`, `WorldRenderer::hand_over`);
  - the first three frames wait for each stage and print `FIRST FRAMES: ...` with times;
  - a reset names the stage it happened in, then the window opens again with a smaller size and larger surfels;
  - without 64-bit atomics the window starts with `preset=low size=960x540`.

## Step 1: make it start

1. Run it and keep the whole output. If it runs, go to step 2.
2. If it reports a reset, note the stage and the time.
   - Around 2 s: that stage is too long for one dispatch. Split its indirect dispatch into chunks.
   - Much shorter: look for a crash instead, such as an out-of-bounds access, a driver compiler bug, or memory. Windows' Event Viewer (System log, source `nvlddmkm` or `Display`) tells a timeout (4101) from other faults. Try `size=320x180`, `shadows=off`, `grass=off`, `occlusion=off` one at a time.
3. For memory, watch "Dedicated GPU memory" in Task Manager. The surfels take about 212 MiB, the queues about 60, plus targets. `memory_hints: Performance` in `gpu.rs` reserves large blocks; try `MemoryUsage`.
4. Don't raise the Windows timeout in the registry as a fix. It hides the problem on this computer only.

## Step 2: measure

- `python scripts/world_check.py bench preset=low size=960x540` prints the median frame and each stage's GPU time. In the window, Tab shows them live.
- Close other GPU programs, repeat three times, and use medians. Set `vsync=off`.
- The world takes 50 s to build at each start. Consider storing the built world in `target/` first, keyed by a hash of the generator's sources and the seed. It speeds up every later round, and the owner's starts too.

## Step 3: the bit-equal rounds

```
python scripts/world_check.py baseline preset=low size=960x540
# change one thing, then
cargo build --release --bin world
python scripts/world_check.py compare
python scripts/world_check.py bench preset=low size=960x540
```

`baseline` films twice to check that the card repeats itself. Keep an optimization only if it says BIT-EQUAL and the gain is larger than the noise. One commit per optimization, with before and after times. Take a new baseline after merging other work.

Ideas, roughly by expected gain. Let the measurements decide:

1. **Splatting without 64-bit atomics.** Kepler takes the 32-bit path, which draws every cluster twice: depth, then identity (`splat.wesl`). Skip clusters in the second pass that no longer reach the depth buffer, and test the depth before the atomic.
2. **Cluster culling before drawing:** back-facing cones, clusters smaller than a pixel, and tighter bounds.
3. **Shadows:** the near cascade is redrawn every frame. Cull casters against what is visible, and keep the parts of the map that did not change.
4. **Lighting** (`shade.wesl`): sort tiles by what they need (sky, sea, metal, plain) and dispatch each kind with only its code. Leave rays and samples early only where the result can't change.
5. **Traversal** (`traverse.wesl`): fewer levels per frame by starting from last frame's cut, but only if the result is the same set.
6. **Memory traffic:** this card has little bandwidth. Look at the sizes of the G-buffer (16 bytes per pixel), the sea layer and the HDR targets, and at clearing only what is used.
7. **Workgroup sizes and memory layout** for Kepler: no fast shared-memory atomics, and slow storage-buffer reads compared with uniforms.
8. **CPU side:** submissions per frame (`split=off` shows their cost), buffer writes, and the animals' and character's updates.

Traps: floating-point sums change when reordered, so "the same maths" is often not bit-equal. The image also depends on the previous one through temporal smoothing, so one early difference spreads.

## Step 4: the fallback

- One plain knob for the owner: **Detail: low, medium, high, ultra**, and "Surfel size" (`lod=`) for fine tuning. Larger surfels are fewer and faster.
- An Escape menu and a console are being built on the main branch in `src/world/app.rs`. Pull before you start here, and add settings to that menu instead of making another.
- `.env` works already: any option as `WORLD_NAME`, e.g. `WORLD_PRESET=low`. See `.env.example`. New options appear there by themselves once `Options::set` knows them. The menu should be able to save into it.
- Settings worth adding: a render scale below the window size with a good upscale (probably the largest gain), shadow distance and refresh rate, reflections off, grass distance, spray and snow amounts, number of animals, bloom.
- A **target frame rate** setting that adjusts the render scale and surfel size by itself, slowly and without visible steps.
- Never lower quality silently. Say so in the Tab panel.

## Rules

- Surfels everywhere: no triangles, textures or sprites as a shortcut. That is the point of this engine.
- Keep all tests passing: `cargo test --release --lib world` and `cargo test --release --test world_gpu`. Don't weaken any.
- Other work is going on in `app.rs`, `play.rs`, `clouds.rs`, `sky.wesl`, `wildlife.rs` and new files. Keep changes there small, and pull often.
- Follow the style in WORLD.md and the code: short, plain comments.
- Finish with a table in WORLD.md: each stage before and after on this card, at which size and quality, and what is still missing.
