# Surfel World

A procedural island drawn entirely with oriented surfels. There is no triangle, vertex buffer, render pass or draw call: every pixel is written by a compute shader, and the finished image is copied to the window.

![Morning in the glade](docs/world/summer.jpg)

```
cargo run --release --bin world
cargo run --release --bin world -- scene=grow
cargo run --release --bin world -- scene=stress:1000000
cargo run --release --bin world -- preset=low size=960x540     # older GPUs
cargo run --release --bin world -- shot=winter.png season=2.1 hour=10
cargo run --release --bin world -- help
```

## Things to try

| Key | Action | Key | Action |
|---|---|---|---|
| Click, then mouse | look around (Esc releases, Esc again quits) | `T` | time-lapse: days and seasons fly by |
| `WASD`, `Space`, `C` | move, up, down | `[` `]` | time of day |
| `Shift` | go fast | `,` `.` | season |
| `F` | walk or fly | `-` `=` | wind |
| `R` | reset the view | `;` `'` | clouds |
| `V` | cycle debug views | `P` | pause animation |
| `1` `2` | less or more detail | `N` | regrow the tree (`scene=grow`) |
| `O` `L` `G` | toggle occlusion culling, shadows, grass | `F2` | screenshot |
| `Tab` | hide the panel | | |

`hour`, `season`, `wind`, `clouds`, `fog`, `age` and `orbit` accept ranges, so a film is one command:

```
cargo run --release --bin world -- scene=grow age=0.02..1 orbit=0..70 frames=120 movie=frames
```

## What is procedural

- **Trees** (`tree.rs`). Space colonization: branches grow towards points of free light and use them up. Limb thickness follows the pipe model, so cross-sections add up at every fork. Joints are stored in birth order, which means any prefix of the list is a younger version of the same tree; that is how `scene=grow` works. Seven species share the code: oak, birch, spruce, willow, cherry, dead snag and bush.
- **Terrain** (`terrain.rs`). Ridged noise shaped into an island, then eroded by simulated raindrops that carve gullies and deposit sediment. The CPU keeps a Hermite height field; the GPU invents surfels from it on demand, adding finer noise octaves as you approach. No terrain surfel is ever stored.
- **Grass** is generated the same way, one blade per compute lane.
- **Rocks, ruin and lanterns** (`props.rs`). The ruin is CSG built with the engine's own `FieldProgram`. The teapot is `mesh_output.msh`.
- **Forest** (`scatter.rs`). Placement follows height, slope, moisture and light, so willows line wet ground and spruces climb.

## How it stays fast

1. **Cluster hierarchy** (`asset.rs`). Surfels are grouped 64 to a cluster. Four clusters merge into one parent of 64 larger surfels with the same total area, and so on up to a single root. Unlike triangle LODs, neighbouring clusters may use different levels without cracks, because surfels overlap instead of sharing edges.
2. **GPU traversal** (`traverse.wesl`). Each frame walks the trees breadth-first with indirect dispatches and stops where surfels reach the target size in pixels.
3. **Two-phase occlusion culling**. Clusters are tested against last frame's depth pyramid. Rejected ones are retested against this frame's, so nothing goes missing when the camera moves.
4. **Stochastic simplification**. When a whole tree needs fewer than 16 surfels, a stable random subset of trees is drawn, enlarged to cover for the rest. Cost then grows with the logarithm of the view distance.
5. **Visibility buffer** (`splat.wesl`). Depth and identity go into one 64-bit atomic. GPUs without those atomics get a two-pass 32-bit path. Shading happens once per pixel.
6. **Shadow cascades** skip casters whose shadow cannot reach the view, and the widest cascade is redrawn every eighth frame.

A stored surfel takes 16 bytes.

## Lighting

Single-scattering atmosphere, ray-marched clouds that also shade the ground, height fog with sun shafts, light through leaves, an analytic ray-traced sea with screen-space reflections, moonlight, stars, lanterns and fireflies. Temporal antialiasing, bloom and AgX tone mapping finish the image.

## Measurements

**These come from a software GPU**: llvmpipe, which runs Vulkan on the CPU, with four 2.3 GHz Xeon cores. They show how the work scales. They do not predict frame rates on a real GPU, where this has not been measured yet. Median frame times at 1280x720:

| Forest (`scene=stress:N`) | Virtual surfels | Clusters drawn | Frame |
|---:|---:|---:|---:|
| 1,000 trees | 0.37 billion | 69,779 | 566 ms |
| 30,000 trees | 11.4 billion | 124,553 | 697 ms |
| 1,000,000 trees | 380 billion | 229,087 | 841 ms |
| 2,700,000 trees | 1,026 billion | 262,315 | 968 ms |

2,700 times more forest takes 1.7 times longer. "Virtual surfels" counts what drawing every tree at full detail would take.

| Island (14.1 billion virtual surfels) | Clusters drawn | Main splat | Shadows | Frame |
|---|---:|---:|---:|---:|
| Default | 147,631 | 295 ms | 823 ms | 1,444 ms |
| `occlusion=off` | 331,520 | 639 ms | 789 ms | 1,810 ms |
| `atomic64=off` (32-bit path) | 147,631 | 503 ms | 860 ms | 1,762 ms |
| `preset=low` | 63,538 | 193 ms | 300 ms | 813 ms |

Shadows are the largest remaining cost. Reproduce any row with `bench=4`, for example `scene=stress:1000000 bench=4`.

![A million trees](docs/world/million.jpg)
![The island from the sea](docs/world/island.jpg)
![Autumn](docs/world/autumn.jpg)
![Winter dusk](docs/world/winter.jpg)

## Tests

`cargo test --release` covers the generators, the hierarchy and shader validation. `tests/world_gpu.rs` renders on the local Vulkan device and checks that:

- occlusion culling does not change the image,
- the 64-bit and 32-bit visibility paths agree,
- twenty times more scene does not mean twenty times more work.

Without a Vulkan device those three report `SKIPPED`.

## Limits

- The renderer needs Vulkan. There is no CPU fallback.
- Point lights cast no shadows.
- Reflections only show what is on screen, plus sky.
- Each traversal queue holds 2^20 clusters. The panel says so if a view overflows it; press `1`.
- `stress:N` above about 2.7 million needs an adapter that allows storage bindings larger than 128 MiB.
