# Surfel World

A procedural island drawn entirely with oriented surfels. There is no triangle, vertex buffer, render pass or draw call: every pixel is written by a compute shader, and the finished image is copied to the window.

![Morning in the glade](docs/world/summer.jpg)

```
cargo run --release --bin world
cargo run --release --bin world -- scene=grow
cargo run --release --bin world -- scene=stress:1000000
cargo run --release --bin world -- preset=minimum target=60 size=960x540     # older GPUs; what they start with
cargo run --release --bin world -- shot=winter.png season=2.1 hour=10
cargo run --release --bin world -- help
```

## Playing

You are Argent, a silver android swordswoman. You start in a glade beside a formal garden, with her tea pavilion under the red umbrella.

| Key | Action |
|---|---|
| Click, then mouse | look around (Esc releases, Esc again quits); wheel zooms |
| `WASD` | run; `Ctrl` strolls |
| `Shift` | sprint. Keep going and it builds into a surge of 38 m/s, trailing afterimages |
| `Space` | jump; hold it to glide on the cape |
| Stand, hold `Ctrl`, then `Space` | giant leap, about 40 m up. A surging run also jumps farther |
| `F` | fly; `Space` and `C` go up and down |
| Left click | cut whatever is in reach; keep clicking for a three-cut combination |
| Right click | throw the cut up to 26 m |
| `Q` | dash |
| `E` | take tea, at the red umbrella. For 90 seconds afterwards she runs 25% faster, the boost fading over the last four |
| `R` | start over with everything mended |
| `B` | free camera |

| Key | World | Key | Engine |
|---|---|---|---|
| `[` `]` | time of day | `V` | cycle debug views |
| `,` `.` | season | `1` `2` | less or more detail |
| `-` `=` | wind | `O` `L` `G` | toggle occlusion culling, shadows, grass |
| `;` `'` | clouds | `N` | regrow the tree (`scene=grow`) |
| `T` | time-lapse: days and seasons fly by | `F2` | screenshot |
| `P` | pause animation | `Tab` | hide the panel |
| Up, Down | pick a setting in the panel | Left, Right | change it: faster or finer |
| | | `F3` | keep the settings in `.env` |

To film the scripted tour (tea, sword practice, leap, surge, flight):

```
cargo run --release --bin world -- tour=0..60 frames=1440 movie=frames
```

To film her moving up close, use `study=walk|run|sprint|jump|slash|face|rest` with `frames=N movie=DIR`. `orbit=` sets the angle around her:

```
cargo run --release --bin world -- study=run frames=240 movie=frames orbit=0..90
```

`hour`, `season`, `wind`, `clouds`, `fog`, `age` and `orbit` accept ranges, so a film is one command:

```
cargo run --release --bin world -- scene=grow age=0.02..1 orbit=0..70 frames=120 movie=frames
```

## What is procedural

- **Trees** (`tree.rs`). Space colonization: branches grow towards points of free light and use them up. Limb thickness follows the pipe model, so cross-sections add up at every fork. Joints are stored in birth order, which means any prefix of the list is a younger version of the same tree; that is how `scene=grow` works. Twelve species share the code: oak, ancient oak, beech (green or copper), birch, pine, spruce, cypress, willow, cherry, maple, dead snag and bush. Each tree also gets a history of its own: a lean, a crooked or forked trunk, sectors of crown lost to storms, dead branches, snapped limbs, burls, a hollow, surface roots, ivy, moss and shelf fungi.
- **Terrain** (`terrain.rs`). Ridged noise shaped into an island, then eroded by simulated raindrops that carve gullies and deposit sediment. The CPU keeps a Hermite height field; the GPU invents surfels from it on demand, adding finer noise octaves as you approach. No terrain surfel is ever stored.
- **Coast** (`shore.rs`). Bays fill with smooth beaches, windy ones grow mini-dunes, and headlands are bare rock. The zones come from exposure, steepness and a slow drift of the seed, and sit in the same texture as the other terrain maps. The grid holds only the broad shape; dune crests, ripples, joints and tilted beds are formulas that the shaders and the collision code share. Sea stacks and fallen blocks are assets (`Crag` in `props.rs`), as is the line of weed at high water.
- **Grass** is generated the same way, one blade per compute lane.
- **Garden** (`props.rs`). Flower borders and round beds, planted flower by flower in drill rows inside clipped box hedges.
- **Rocks, ruin and lanterns** (`props.rs`). The ruin is CSG built with the engine's own `FieldProgram`. The teapot is `mesh_output.msh`.
- **Clouds** (`clouds.rs`). Ten surfel assets: heaped cumulus, sheets of ripples and streaks of ice. A few hundred copies drift with the wind.
- **Forest** (`scatter.rs`). Placement follows height, slope, moisture and light, so willows line wet ground and spruces climb.

## Character, collisions and cutting

- **Argent** (`hero.rs`) is 33 parts (`PARTS`), each a surfel asset whose transform changes every frame. Walking is inverse kinematics driven by distance covered, so planted feet do not slide. Arms, head, and the hips' twist and sway are sprung, so they lag, overshoot and settle. Kimono, cape and hair are panels bent in the shader towards a damped pendulum. See-through cloth is dithered per pixel and resolved by the temporal filter.
- **Face.** She blinks. Her lips, eyebrows and eyelids move to show how she feels (see `feeling`): pleased, worried, amused or squinting into the wind. In a great leap she somersaults once on the way up. Left alone she stands with her weight on one leg and drifts between six poses, such as a hand to her chin or on the hilt.
- **Colliders** (`collide.rs`) are simple shapes on a uniform grid: capsules for limbs, star-shaped radius maps for rocks and the teapot, boxes for the pavilion, the ruin's own distance field. Leaves, bushes and flowers do not collide.
- **Cutting** (`sunder.rs`) never edits surfels. A cut is a plane inside a sphere attached to an instance; the GPU drops what lies on the wrong side, and a second instance of the same asset draws the other half. The fallen half becomes a rigid body, and the exposed face is filled with wood rings or stone. 512 cuts can exist at once, after which the oldest are recycled.
- **Falling leaves** are procedural surfels like the grass. They fall in autumn, blossom falls in spring, and struck trees shed at any time.

## Animals

`wildlife.rs` populates the surroundings of the viewer: gulls that wheel over the shore and rest on the beach, crabs, two parties of small songbirds, a herd of deer, butterflies and a shoal of fish. Like the character they are ordinary assets whose instances move, 320 in all.

They think in fixed steps, so the same seed and time give the same animals at any frame rate. They flee from anyone who comes close, sooner from a runner, and from every cut. They cannot hurt, push or block you. Only the blade fells them: the animal falls, lies still and turns into petals, the rest of its group flees, and after a minute or two another one wanders in from out of sight. `R` brings all of them back. Birds and butterflies roost at night, and there are no butterflies in winter.

## How it stays fast

1. **Cluster hierarchy** (`asset.rs`). Surfels are grouped 64 to a cluster. Four clusters merge into one parent of 64 larger surfels with the same total area, and so on up to a single root. Unlike triangle LODs, neighbouring clusters may use different levels without cracks, because surfels overlap instead of sharing edges.
2. **Continuous detail** (`asset.rs`, `scene.wesl`). Between two tree levels the shader draws only part of each cluster, at least 16 surfels where it has them, and enlarges the ones it draws to keep the same area. Nothing extra is stored.
3. **GPU traversal** (`traverse.wesl`). Each frame walks the trees breadth-first with indirect dispatches and stops where surfels reach the target size in pixels.
4. **Two-phase occlusion culling**. Clusters are tested against last frame's depth pyramid. Rejected ones are retested against this frame's, so nothing goes missing when the camera moves.
5. **Stochastic simplification**. When a whole tree needs fewer than 16 surfels, a stable random subset of trees is drawn, enlarged to cover for the rest. Cost then grows with the logarithm of the view distance.
6. **Visibility buffer** (`splat.wesl`). Depth and identity go into one 64-bit atomic. On that path a surfel first reads the pixel and writes only if it would win, so most surfels never take exclusive access. GPUs without those atomics get a two-pass 32-bit path, which sets every surfel up once, stores it, and leaves out what last frame's depth hides until this frame's has confirmed it. Shading happens once per pixel, in separate kernels for the ground, for everything else, for water and for air: one for all runs out of registers on older GPUs.
7. **Shadow cascades** (`renderer.rs`). The nearest cascade is redrawn every frame and skips casters whose shadow cannot reach the view. The others are kept for a while and must survive a turn, so they draw everything in range, the middle one every second frame and the widest every eighth. A fourth cascade, 8 km wide, holds only the clouds and is also redrawn every eighth frame.

A stored surfel takes 16 bytes.

## Quality and speed

`preset=minimum|low|medium|high|ultra` is the one plain knob. After it come `lod` (surfel size), `scale` (share of the window really drawn), `shadow`, `shadow_every`, `shadows`, `grass`, `grass_distance`, `lamps`, `shafts`, `reflections` and `flakes`; `help` explains them. All can be changed in the panel and kept in `.env`. `KNOBS` in `settings.rs` lists them for any other menu.

`target=60` keeps a frame rate. While frames come late it draws a smaller picture with larger surfels, up to twelve steps, and takes the steps back when there is time. The panel and the console say how far it has gone. Older GPUs start with `preset=minimum target=60 size=960x540` unless told otherwise. In a bigger window they draw the same number of pixels, enlarged.

## Lighting

Single-scattering atmosphere, surfel clouds that shade the ground and each other, height fog with sun shafts, light through leaves, an analytic ray-traced sea with screen-space reflections, moonlight, stars, lanterns and fireflies.

Clouds come in three layers: cumulus, a sheet of small ripples halfway up the sky, and high streaks of cirrus. The cloud cover wanders around the amount set by `clouds`, so a clear sky can gather clouds and lose them again. A cloud is made of puffs that turn to face the eye. They are drawn as a random share of the pixels they cover, thinning towards the rim, and the temporal filter turns that into vapour. The sea has a long swell with sharpened crests, and a glitter path of facets that flash one at a time. Its reflections come from the screen and the sky. Ground-truth ambient occlusion, short contact shadows and caustics on the sea bed fill in what the shadow maps miss. Lanterns throw light through their windows in spokes. Temporal antialiasing, bloom, sun shafts, local exposure and AgX tone mapping finish the image.

## Measurements

### On a GTX 650

A card from 2012 with 384 cores and 1 GB, driver 475.14, Vulkan, 32-bit path. Median times in the garden at 960x540, with `vsync=off bench=60` run three times. The repeats were within 0.3 ms of each other. "Before" is this branch once it stayed up, before any optimization.

| 960x540 | Before | After | Pixels |
|---|---:|---:|---|
| `preset=low` | 312 ms | **109 ms** | nearly the same |
| `preset=low`, at the coast | not measured | 71.5 ms | nearly the same |
| `preset=low scale=0.5` | not measured | 62 ms | a quarter as many |
| `preset=minimum` | not comparable | **12.4 ms**, slow frames (p95) 16.5 | drawn at 346x194, enlarged |
| `preset=minimum`, at the coast | not comparable | 14.2 ms, slow frames 16.5 | drawn at 346x194, enlarged |

Stages of `preset=low`, timed with `careful=on`, which waits after each one and adds about 10 ms in all:

| Stage | Before | After |
|---|---:|---:|
| Near shadows, every frame | 72 ms | 26 ms |
| Middle shadows, every 2nd frame | 45 ms | 17 ms |
| Camera | 88 ms | 38 ms |
| Sea | 25 ms | 1.6 ms |
| Resolve | 24 ms | 9 ms |
| Lighting | 53.5 ms | 18 ms |
| Finishing | 3.5 ms | 3 ms |

"Nearly the same" means that nobody could tell. Each step was compared in 32 images of three films (`scripts/world_check.py`), and all but three were bit-equal. The new splatter and a later change to its order moved 36 and about 10 pixels, because the driver rounds depths differently when the loop around them changes. Leaving out fireflies too far away to be seen moved many pixels, but none by more than 2 of 255 levels. The merge of the boat and the tide pools in between changed the picture on purpose, and was compared with itself.

What is missing:

- **60 fps at `preset=low`.** It would have to take 6.5 times less than now. Work that nobody can see in the picture is close to its end on this card: the latest two changes gained 3% and 1%. 60 fps needs `preset=minimum`, so a smaller picture.
- **60 fps in full screen without a loss.** Playing in the 960x540 window, with animals and character, the panel showed 66 to 83 fps. Going to full screen and back, the detail went three or four steps lower, to about 250x139 pixels, to keep 60.
- **120 fps.** Not worth it here: even a picture of 192x108 takes 7.6 ms a frame, and 11.9 when shadows are due, of the 8.3 there would be.
- Animals and bloom have no setting of their own. Finishing, bloom included, takes 1.5 ms at `preset=minimum`; the animals were not measured.

To compare pixels, `stable=on` puts the queues in order on the CPU, so that a film comes out the same every time, and `settle=N` sets how many frames are drawn before each saved image. Finished pieces of the world are kept in `target`, which cuts the start from over a minute to a few seconds; `SURFEL_CACHE=off` builds everything anew.

### On a software GPU

**These come from a software GPU**: llvmpipe, which runs Vulkan on the CPU, with four 2.3 GHz Xeon cores. They show how the work scales. They do not predict frame rates on a real GPU. The tables are older than the continuous detail, shadow schedule, cloud, sea and character changes above, so their numbers may not match the current build. Median frame times at 1280x720:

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
- Only the strongest lamp at a point casts a shadow, and only from what is on screen.
- Flower beds, bushes and grass cannot be cut.
- Reflections only show what is on screen, plus clear sky.
- Clouds have a skin and some backing, not a filled volume, so flying into one shows its layers.
- Each traversal queue holds 2^20 clusters. The panel says so if a view overflows it; press `1`.
- `stress:N` above about 2.7 million needs an adapter that allows storage bindings larger than 128 MiB. The island's surfels take 176 MB and are split over two bindings where one is too small.
