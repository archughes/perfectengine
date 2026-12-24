# Handoff: 60 fps on the GTX 650

For a Claude Code worker on the owner's Windows computer. Start with:

> Read docs/GPU_HANDOFF.md and carry it out.

## Resync, 24 December: your 17 commits are in the main branch

`claude/kind-ride-nz8wek` now contains `perf/gtx-650` up to `4ceaedc`, merged with everything that was built meanwhile. To follow:

```
git switch perf/gtx-650
git fetch origin
git merge origin/claude/kind-ride-nz8wek
cargo build --release --bin world
python scripts/world_check.py baseline preset=low size=960x540
python scripts/world_check.py bench preset=low size=960x540
```

If you have pushed nothing since `4ceaedc`, this is a fast-forward. The picture has changed (sky, clouds, sand), so old baselines are void. Please report both benches, before and after, so that we know what the new things cost on the real card.

### What is new, and where to look for its cost

| New | Where | What it adds each frame |
|---|---|---|
| Moon, stars, planets, meteors as surfels | `heavens.rs`, `heavens.wesl` | A few more roots, drawn at night. They skip `surfaces`; `air` lights them |
| Clouds in shells and loose fillings, holes torn by flying through | `clouds.rs`, `holes.rs`, `holes.wesl` | 437 clouds and 8 fillings. With a hole open, every puff near it walks a list of points: in `traverse`, in `fetch_surfel`, in the splat's `uncut` and in `resolve`. Nothing while no hole is open |
| Digging, castles, tunnels | `sand.rs`, `sandbox.rs`, `tunnel.rs`, `sand.wesl` | `moved_ground` on every terrain surfel, `moved_range` on every terrain cell, `worked_sand` on every ground pixel. All start with a look into a coarse grid. **The first suspect if the ground got slower** |
| A boat that is cut, capsizes and sinks | `wreck.rs` | Up to 643 moving parts, in the worst case |
| Animals with a daily life | `habits.rs`, `wildlife.rs` | CPU only |
| Escape menu, console, new keys | `menu.rs`, `console.rs`, `controls.rs`, `overlay.rs` | The text is enlarged in `present` |

Room for moving instances went up: `MAX_PARTS` 768, `MAX_LIVE` 1280.

### What was changed in your code to fit

- **Settings:** your knobs are now the rows of the Graphics page in the Escape menu, and arrows, Enter or the mouse turn them. `Choice::set` is the one place that reads a value, for the command line, `.env`, the menu and the console. A new knob needs a line there, one in `Choice::value` and one in `KNOBS`. Saving goes through `settings::save`, which keeps the remarks in the file. The Tab panel's arrow keys and F3 are gone.
- **`splat.wesl`:** two fixes from the main branch had to go through your `Splat` record. Discs that reach the plane of the eye are tested ray by ray (`Disc`, worked out again from the record). Puffs that a hole may cut carry one bit in `kind_bits` (`CUT_BY_HOLE`), and `uncut` finds the hole again for each puff.
- **`resolve.wesl`:** lights in the sky leave `things` early, before `finish`.
- **`present`:** the size of the picture and the corner of the text are packed, 16 bits each.
- **`cache.rs`** also knows `heavens.rs`, `holes.rs`, `sand.rs`, `wreck.rs` and `habits.rs`. **Whoever adds a file that makes scenery has to add it there.**

### What to do next

1. Check that it stays up: two minutes of play, with `preset=minimum` and `preset=low`, once in full screen.
2. Bench glade, coast and above, by day and at night (`hour=22.5 day=6`). Compare with `4ceaedc`.
3. Win back what the new things cost, bit-equal first.
4. Watch these scenes too. They film her doing it: `study=pierce` (cloud hole), `study=dig`, `study=castle`, `study=tunnel`, `study=sink`, each with `at=` and `look=` or `frames=N movie=DIR`.

Still being built, and coming in the same way: fire, rain and lightning, a waterfall, footprints and cut grass, and sound. Each will add surfels and one or two shader kernels. Merge often, in small steps.

## Goal

1. **First:** `cargo run --release --bin world` opens and stays open on the NVIDIA GeForce GTX 650 (Vulkan, driver 475.14).
2. **Main goal:** 60 fps (16.7 ms) at 960x540 with `preset=low`, without changing a single pixel.
3. **Fallback:** after about three rounds of bit-equal work, reach 60 fps with quality settings, in the Escape menu and in `.env`. Go for 120 if there is room.

Tell the owner what is realistic as soon as you have numbers. This card is from 2012: 384 cores, 1 or 2 GB of memory. It may well need the fallback.

## State of things

- Branch `claude/kind-ride-nz8wek`. Work on your own branch from there, for example `perf/gtx-650`.
- Everything in `src/world/` was developed on a *software* GPU. Distrust the timings in WORLD.md. The ones below are real.
- It starts, but it is far too slow, and it crashes once frames overlap.

### What the owner's card measured

Milliseconds per stage, with a wait after each, steady frames, build `43ef8e1`:

| Stage | 960x540, low (lod 1.7, shadow 1024) | 960x540, lod 1.8, shadow 768 | 720x405, lod 3.2, shadow 512 | 540x303, lod 5.8, shadow 512 |
|---|---:|---:|---:|---:|
| Draw shadows 0 (every frame) | 440 | 250 | 100 | 99 |
| Draw shadows 1 (every 2nd) | 282 | 170 | 73 | 72 |
| Draw shadows 2 (every 8th) | 144 | 86 | 39 | 39 |
| Draw | 277 | 300 | 150 | 27 |
| Draw what was hidden | 28 | under 20 | 27 | under 20 |
| Sea | 117 | 115 | 76 | **209** |
| Lighting | 118 | 105 | 45 | 23 |
| Resolve | 34 | 32 | 23 | under 20 |
| Cull (main view) | 49 | 31 | under 20 | under 20 |
| **Frame** | **1,270 to 1,400** | **1,000 to 1,120** | **490** | **420 to 450** |

What this says:

- 60 fps needs about **80 times** less time than `preset=low` takes. Tuning loops won't do that alone. Look for work that should not happen at all.
- **Shadows are the largest cost**, about half of a frame. The near cascade is drawn from scratch every frame. Its floor of 99 ms at 512x512 does not depend on detail, so something is constant: count the clusters and surfels that reach it, and see how many fall on the same texel.
- **Drawing the main view** drops with larger surfels, as it should.
- **The sea gets dearer with larger surfels** and a smaller window, which is wrong. It is also drawn in the glade, where hardly any of it can be seen. Suspect huge discs that loop over their whole bounding box, and culling that lets hidden sea through.
- Frames with few surfels still take 400 ms. Measure the fixed costs: empty dispatches, clears, waits (`split=off`, and one empty stage), and 16 to 20 submissions per frame.

### The crash, yours to fix

- "Unexpected error variant (driver implementation is at fault)" came just after the three watched frames, on looking around and on going full screen. Then the retries failed one after another, and the last one panicked with "We timed out while waiting on the last successful submission to complete!".
- Watched frames wait after each stage (`careful`). The ones after them do not, so unfinished work piles up. That fits a Windows reset (TDR), but nobody has looked at the event log yet.
- **Fixed on this card.** The fix that was used
  - keeps waiting after each stage until frames take less than 0.12 s, and watches again after a new size;
  - goes down to a new `preset=minimum size=640x360` when still too slow and no quality was asked for, and says so;
  - makes the first retry really smaller (today it repeats the same settings);
  - survives the panic when a lost renderer is dropped.

## Step 1: make it stay up

1. Fix the crash. Then look around, go full screen, come back, and play for two minutes, once with no options and once with `preset=low size=960x540`.
2. If it reports a reset, note the stage and time, and look at Windows' Event Viewer (System log, source `nvlddmkm` or `Display`). Event 4101 is a timeout.
   - Around 2 s in one stage: split its dispatch into chunks. At 1920x1080 the stages take about four times longer.
   - Much shorter: look for out-of-bounds access, a driver compiler bug, or memory. Turn off `shadows`, `grass` and `occlusion` one at a time.
3. For memory, watch "Dedicated GPU memory" in Task Manager. The surfels take about 212 MiB, the queues about 60, plus targets. `memory_hints: Performance` in `gpu.rs` reserves large blocks; try `MemoryUsage`.
4. Don't raise the Windows timeout in the registry as a fix. It hides the problem on this computer only.
5. **Full screen on this card needs a render scale**: draw at, say, 640x360 and enlarge in the `present` kernel. Consider doing this first.

## Step 2: measure

- `python scripts/world_check.py bench preset=low size=960x540` prints the median frame and each stage's GPU time. In the window, Tab shows them live.
- Close other GPU programs, repeat three times, and use medians. Set `vsync=off`.
- The world takes 51 s to build at each start. Consider storing the built world in `target/` first, keyed by a hash of the generator's sources and the seed. It speeds up every later round, and the owner's starts too.

## Step 3: the bit-equal rounds

```
python scripts/world_check.py baseline preset=low size=960x540
# change one thing, then
cargo build --release --bin world
python scripts/world_check.py compare
python scripts/world_check.py bench preset=low size=960x540
```

`baseline` films twice to check that the card repeats itself. Keep an optimization only if it says BIT-EQUAL and the gain is larger than the noise. One commit per optimization, with before and after times. Take a new baseline after merging other work.

Start with whatever the table above calls wrong. Then these ideas, roughly by expected gain. Let the measurements decide:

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

## Compile time

- The first build took 2 min 35 s. A change is coming that limits the image library to PNG and JPEG, which removes 68 of 291 crates.
- Measure with `cargo build --release --bin world --timings`, a full build and one after touching `shade.wesl`.
- Worth trying on Windows: the LLVM linker (`linker = "rust-lld.exe"` for `x86_64-pc-windows-msvc` in `.cargo/config.toml`), a Defender exclusion for `target` (ask the owner first), and shaders in a small crate of their own, so that Rust changes don't recompile them and the other way round.

## Rules

- When this handoff is finished, push everything and tell the owner. The project continues in another repository after that.

- Surfels everywhere: no triangles, textures or sprites as a shortcut. That is the point of this engine.
- Keep all tests passing: `cargo test --release --lib world` and `cargo test --release --test world_gpu`. Don't weaken any.
- Other work is going on in `app.rs`, `play.rs`, `clouds.rs`, `sky.wesl`, `wildlife.rs` and new files. Keep changes there small, and pull often.
- Follow the style in WORLD.md and the code: short, plain comments.
- Finish with a table in WORLD.md: each stage before and after on this card, at which size and quality, and what is still missing.
