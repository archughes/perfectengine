# Phase 3 — Function-generated surfel/implicit-field architecture

**Status:** Complete. Final local compile, test, sampled-grid, and cache-update validation passed on 2026-12-17. Phase 3 remains isolated from the production renderer.  
**Base:** `main` at `aef541ed544afaaa2424245c2670dff584c3fd1a`.  
**Working branch:** `phase/03-surfel-sdf-architecture`.

## 1. Objective

Investigate and prototype a composite representation in which a procedural implicit field defines an object's geometry and an adaptive set of oriented surfels provides an efficient renderable surface cache.

The intended idea is not simply to replace one dense SDF volume with a point cloud. The field should be function-generated and queryable; the surfels should be derived, updateable surface elements that retain local orientation and footprint. The design must be compared against the current point-splat path and against a conventional sampled SDF before committing to a long-term representation.

Keep the existing `Pixel` renderer operational as a reference/control path throughout this phase. Do not merge away the old representation until the hybrid demonstrates correctness and a measurable advantage.

## 2. Current engine findings

There is **no SDF implementation in the current repository**. This phase is a new representation architecture, not a transfer from an existing SDF.

The current model is a flat collection of `Pixel` records:

```rust
#[repr(C)]
struct Pixel {
    id: u32,
    x: f32, y: f32, z: f32,
    r: f32, g: f32, b: f32, a: f32,
    size_factor: f32,
}
```

The record is 36 bytes. It carries position, color/alpha, an object identifier, and a scalar splat-size factor. It has no normal, tangent frame, material index, topology, connectivity, or signed-distance information. The renderers project each sample and expand it to a screen-aligned square footprint based on `size_factor`; the CPU and WESL GPU paths resolve depth independently.

Other relevant observations:

- `types/object.rs` is an unused placeholder containing a transform and `Vec<Pixel>`; there is no working scene/object ownership layer yet.
- `test_helper.rs` generates a regular-lattice cube shell. It is a synthetic point-sample generator, not a surface reconstruction system.
- `model_helper` reads Gmsh node blocks and creates `Pixel` records. It does not use element connectivity to recover triangles/faces or derive normals. Texture values are assigned through a projected image lookup rather than preserved mesh UVs.
- The CPU renderer is a useful deterministic reference for its current square-splat/depth behavior, but it is not a geometric oracle for normals, continuous surfaces, or SDF distance.
- The GPU renderer now uses the WESL shader build pipeline and separate depth-gather / projection-resolve stages. GPU image output is still not qualified as semantically equivalent to the CPU path.

These findings mean the first prototype should be independent of the legacy Gmsh-to-`Pixel` loader. Establish known analytic geometry first, then investigate mesh ingestion as a later adapter.

## 3. Representation alternatives

| Candidate | Strengths | Limitations | Phase 3 role |
|---|---|---|---|
| Current `Pixel` splats | Simple, compact, already renders; baseline exists | No surface orientation or continuous inside/outside query; square screen-space footprints | Preserve as control |
| Oriented surfel set | Natural surface rendering; position, normal, radius, and appearance are explicit; no mesh connectivity required | Surface-only; gaps/overlap and curvature need managed sampling; no intrinsic interior or collision volume | Rendering cache / comparison |
| Dense sampled SDF | Continuous distance queries on a grid; straightforward local sampling | Memory scales with volume resolution; sampling and updates can be expensive; resolution-dependent detail | Baseline comparison, not assumed destination |
| Procedural implicit field | Compact parameters/program; deterministic regeneration; direct queries without storing a dense volume | Evaluation cost; general function may not be a true Euclidean SDF; GPU execution needs a stable program format | Candidate geometry source |
| Field + adaptive surfels | Field retains continuous geometry/query semantics while surfels provide renderable oriented samples; local cache can be regenerated | More complex invalidation, sampling, and synchronization; needs explicit field error bounds | Preferred hypothesis to test |

### Recommended working hypothesis

Treat the procedural field as the geometric source of truth and the surfel set as a derived cache:

- **Field:** evaluates a local-space implicit value, material, and a conservative distance/step bound.
- **Surfel:** stores surface position, unit normal, footprint radius, and material/appearance reference.
- **Object instance:** stores the field/program, local bounds, object transform, material table, surfel cache, and generation/version metadata.
- **Renderer adapter:** converts surfels to the existing `Pixel` format for the first visual comparison. This keeps the first prototype out of the WESL renderer and avoids changing the current GPU record layout prematurely.

The field value must not automatically be called an exact SDF. Primitive distance functions can be exact; min/max CSG and smooth-composition operators generally preserve a useful implicit surface but can produce non-Euclidean interior distances or approximate distance values. The API and tests must distinguish exact signed distance, approximate distance estimate, and arbitrary implicit value.

## 4. Candidate field contract

Start with a CPU reference evaluator. Keep this contract conceptual until the first tests clarify the required guarantees:

```rust
struct FieldSample {
    value: f32,
    material_id: u32,
    lipschitz_bound: f32,
}

trait ImplicitField {
    fn sample(&self, local_position: Vec3) -> FieldSample;
}
```

The value is zero on the surface, negative inside, and positive outside for closed solids. `lipschitz_bound` is an upper bound for safe conservative stepping, not a claim that the value is exact distance. Gradients can initially be analytic for primitives and central-difference for the generic reference path.

A GPU implementation should not depend on arbitrary Rust closures or virtual dispatch. Evaluate whether a compact, flattened instruction stream / field-node buffer can represent the CPU expression graph without excessive branching or stack use. Keep the first version CPU-only until its semantics and test fixtures are stable.

## 5. Surfel generation strategy to evaluate

Compare analytic sampling for known primitives with a general adaptive sampler for arbitrary fields.

The general sampler candidate is a bounded octree/adaptive-cell process:

1. Begin with an object-local AABB.
2. Use the field value and a conservative Lipschitz bound to reject cells that cannot contain the zero set.
3. Subdivide cells whose bounds may intersect the surface until the target positional/footprint error is reached.
4. Refine a surface point within each retained cell (for example, bracketed root refinement).
5. Compute the normal from the field gradient and create a surfel with a radius tied to the local cell footprint.
6. Deduplicate neighboring samples and test coverage at cell boundaries and high-curvature regions.

The sampler must expose its maximum surface approximation error and not merely return an arbitrary sample count. Adaptive density should respond to curvature and requested geometric error, not just a fixed global point count.

## 6. Required first fixtures

Implement the evaluator and tests before changing either renderer. Start with:

- Sphere: exact signed distance and analytic normal.
- Axis-aligned box: exact primitive distance, face and corner normal behavior.
- Capsule or torus: a curved/non-spherical test that catches incorrect gradient and bound assumptions.
- Union, intersection, and subtraction of two primitives: zero-set correctness and explicit checks for where the composed value is approximate rather than exact.
- Transform: translation, rotation, and uniform scale; non-uniform scale must either be handled correctly or rejected/documented.
- Determinism: identical field program, seed, bounds, and error target yield identical surfel output.
- Sampler coverage: no missed sign-changing surface cells, bounded point-to-surface error, no pathological duplicate clusters, and correct normal orientation.

Use analytic answers where available. Do not invent a single global SDF tolerance for all operations; report separate geometric error and distance-value error.

## 7. Benchmark and comparison requirements

Use the Phase 1 CPU timings as the historical starting reference (800×600, 5 warmup and 30 measured frames):

| Samples | Mean ms | Median ms | p95 ms | Max ms |
|---:|---:|---:|---:|---:|
| 10,000 | 288.02 | 286.73 | 326.51 | 363.43 |
| 100,000 | 383.53 | 369.79 | 431.91 | 640.43 |
| 1,000,000 | 927.43 | 938.50 | 993.42 | 1,016.57 |

These are historical measurements from the original CPU renderer on the user's older Intel i7-920 Windows system, not current hybrid results and not GPU timings.

For each prototype, record:

- field-program build time and per-query evaluation cost;
- surfel generation time, output count, and maximum measured surface error;
- resident and transient memory, including field program, surfels, and any acceleration structure;
- render mean, median, p95, and maximum at comparable resolutions and sample/quality targets;
- update cost after changing a local primitive or parameter;
- deterministic output hashes or equivalent reproducibility checks.

Benchmark equal visual/geometric error budgets where possible. A lower render time at materially lower surface quality is not a win.

## 8. Rapier boundary for the next phase

Do not couple Rapier into this phase. Define the representation so collision can be built independently later.

The future collider source should prefer direct primitive-to-Rapier shapes when available. For arbitrary non-convex static geometry, a generated triangle mesh or heightfield may be appropriate. For dynamic non-convex rigid bodies, evaluate convex decomposition/compound shapes rather than assuming a triangle mesh is suitable. Do not use the rendering surfel cloud itself as a physics collider without a separate collision-quality argument.

Rapier's current collider guide describes primitive, convex, triangle-mesh, heightfield, and voxel collider families, and cautions against triangle meshes on dynamic rigid bodies in favor of convex decomposition where appropriate: https://rapier.rs/docs/user_guides/rust/colliders/

## 9. Phase 3 work sequence

1. **Representation audit and contract** — completed at source-reconnaissance level; refine the field/surfel contracts from test requirements.
2. **CPU field evaluator** — primitive functions, transforms, CSG composition, material propagation, and explicit distance-bound semantics.
3. **Adaptive surfel generator** — analytic primitive samplers plus a generic adaptive sampler, with coverage/error tests.
4. **Legacy rendering adapter** — convert generated surfels into legacy `Pixel` splats; compare output without altering the WESL pipeline.
5. **Comparative benchmarks** — quality-normalized cost, memory, generation, update, and rendering metrics.
6. **GPU representation decision** — only after CPU semantics are stable, compare packed surfel/field layouts and implement a small WESL prototype.
7. **Migration decision** — retain both paths unless the hybrid meets its explicit exit criteria.

## 10. Exit criteria

Phase 3 is ready to close only when:

- the field contract differentiates exact SDFs from approximate/implicit values;
- primitive, transform, CSG, gradient, and conservative-bound tests pass;
- generated surfels have deterministic output and a measured maximum surface error;
- coverage and normal orientation pass sphere, box, capsule/torus, and CSG fixtures;
- memory and performance are compared fairly against the legacy Pixel path and a sampled-SDF baseline;
- an update/invalidation strategy is demonstrated;
- the legacy renderer remains available as a control;
- the team makes an evidence-based decision about whether this hybrid merits migration.

No Rapier dependency, collider integration, procedural world systems, or destructive replacement of the current renderer is included in this phase.

## 11. Research references

- Pfister et al., **Surfels: Surface Elements as Rendering Primitives**, SIGGRAPH 2000. Defines surfels as surface primitives without explicit connectivity and discusses per-surfel depth, color, and normals: https://www.merl.com/publications/TR2000-10
- Carrera et al., **Dual Contouring of Signed Distance Data**, SIGGRAPH 2026. Relevant to later extraction of explicit meshes from sampled distance data, especially sharp features: https://gatc.cs.columbia.edu/projects/dual-contouring-of-signed-distance-data.html
- Rapier, **Colliders**. Reference for the separate future physics representation and collider-shape constraints: https://rapier.rs/docs/user_guides/rust/colliders/


## 12. Implementation progress

### 12.1 CPU implicit-field reference evaluator

Added `src/geometry/implicit.rs` as the first Phase 3 implementation slice. It is CPU-only and does not alter the legacy renderers or WESL shaders.

Current features:
- `Vec3` math for geometry queries.
- Exact primitive signed-distance evaluators for sphere, rounded box, and capsule.
- Union, intersection, and subtraction composition with material selection.
- Explicit `DistanceQuality` metadata: exact primitive distance versus approximate CSG distance.
- A conservative Lipschitz bound carried with each sample.
- Translation, X/Y/Z Euler rotation, and positive uniform-scale transforms.
- Central-difference outward normal estimation.
- Input validation and analytic unit tests for primitives, CSG, transforms, normals, and invalid inputs.

The evaluator uses an expression tree rather than arbitrary closures. This keeps the CPU API testable while leaving a path to flatten the program into a GPU-friendly instruction representation later.

**Validation status:** source and tests are committed on the Phase 3 branch, but have not yet been compiled or executed locally. Do not proceed to sampler integration or GPU field evaluation until the local test run passes and any failures are fixed.

### 12.2 Immediate next work

The first deterministic adaptive sampler prototype is now implemented in `src/geometry/sampling.rs`. Next:
1. Validate the updated branch locally, including the sampler tests and application smoke test.
2. Review the coverage results and tighten the sampler where the tests expose gaps.
3. Convert generated surfels into legacy `Pixel` splats through a comparison adapter.
4. Benchmark generation, memory, and rendering before deciding whether a packed WESL surfel/field representation is justified.


### 12.3 First local validation handback and startup regression

The first local checkout of this branch reported:

- `cargo check --all-targets`: **PASS**, with one unused-import warning in the benchmark binary.
- `cargo test --bin perfectengine`: **PASS**, 17 tests (including all 7 implicit-field tests).
- `cargo test --bin perfectengine-benchmark`: **PASS**, 20 tests.
- `cargo run --bin perfectengine`: **FAIL at runtime** before the render loop, in `model_helper::load_texture`.

The runtime failure was an integer underflow in the old Gmsh texture overlay path. It subtracted unsigned texture-centering offsets from signed projected screen coordinates. Negative or left-of-origin coordinates could therefore panic in debug builds; casting negative projected coordinates to `u32` also made the bounds check incorrect.

The Phase 3 branch now:
- computes the texture's screen-space origin with signed `i64` arithmetic;
- maps projected `i32` coordinates to an optional in-bounds texture coordinate before reading a texel;
- handles textures larger than the viewport and offscreen projections without unsigned wraparound;
- includes four regression tests for negative, out-of-origin, valid, and negative-origin mappings;
- fixes the benchmark warning by using the imported `RendererDiagnostics` type alias in the diagnostics function signature.

The user subsequently reported that the startup issue "looks fixed." That is a positive local confirmation, but no exact command output or test counts were included in that message. Keep the full latest-head check/test validation open; the texture-coordinate regression tests were added after the earlier 17/20 test runs. The runtime crash was a pre-existing asset-loader defect exposed by the requested app smoke, not a failure of the implicit evaluator.

### 12.4 Deterministic adaptive surfel sampler prototype

Added `src/geometry/sampling.rs` and exported it from `src/geometry/mod.rs`. The implementation remains CPU-only and leaves the Pixel and WESL renderers untouched.

Current behavior:
- Accepts a validated object-local AABB and a target maximum leaf-cell diagonal.
- Traverses the bounds in a fixed-order octree.
- Rejects cells when the center field value exceeds the cell's half-diagonal multiplied by the field's Lipschitz bound.
- Subdivides retained cells until the target diagonal is met, or reports a maximum-depth failure.
- Finds zero crossings along the twelve cell edges with fixed-iteration bisection.
- Uses deterministic interior projection seeds when a candidate cell has no edge sign change, to catch small enclosed or tangential surface patches.
- Estimates outward normals through the field evaluator's central differences.
- Carries material IDs and an approximate local support radius on each surfel.
- Deduplicates with quantized position bins in a `BTreeSet`, preserving deterministic traversal/output order.
- Enforces explicit maximum-depth, visited-cell, and surfel-count budgets.

The result reports visited/rejected/leaf cell counts, the largest retained cell diagonal, and the maximum absolute field value at emitted surfel positions. These are useful diagnostics, but **they are not a formal Hausdorff-distance or complete-surface-coverage guarantee**. The edge-crossing and projection methods are a first sampler heuristic; coverage, thin features, close surfaces, and difficult CSG cases still need adversarial tests.

Six sampler tests are included:
- sphere samples lie near the analytic zero set and have outward unit normals;
- a deterministic set of sphere directions is covered within a coarse target-relative distance;
- repeated runs produce identical results;
- rounded-box sampling follows the surface and includes face normals;
- capsule sampling follows the curved surface and preserves material IDs;
- invalid configuration and insufficient subdivision depth are reported.

**Sampler validation status:** committed to the Phase 3 branch but not yet compiled or executed on the user's machine. The sampler test additions raise the expected `perfectengine` test count to 27 (10 existing + 7 implicit + 4 texture-coordinate regression + 6 sampler tests). The benchmark binary does not import `geometry`; its expected count is 24 (20 existing + 4 texture-coordinate regression tests). Confirm actual counts from local output rather than treating these expectations as test results.


### 12.5 Legacy Pixel comparison adapter

Added `SamplingResult::to_pixels` as a deliberately narrow bridge to the existing point-splat renderer. Callers provide a material-ID-to-RGBA mapping; the adapter preserves object ID and sample positions, and maps the surfel diameter to the legacy `size_factor`. The current renderer has no normal or material system, so normals are not represented in the converted Pixel data. One adapter test checks the mapping. This enables controlled visual comparison without replacing or modifying the renderer.


### 12.6 CPU geometry-generation benchmark

Added a separate `geometry-benchmark` binary so field/surfel generation can be measured without creating an SDL window or involving CPU/GPU rendering. It supports the sphere, rounded-box, and capsule fixtures, warmup and measured runs, target-error control, and optional JSON output. The report includes generation-time mean/median/p95/max, surfel count and record/allocation bytes, equivalent legacy Pixel count and allocation bytes, a deterministic Pixel-adapter checksum, visited/rejected/leaf cell counts, maximum leaf diagonal, and measured surface residual.

Example local runs:

```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 10 --output results/local/surfel-sphere.json
cargo run --release --bin geometry-benchmark -- --shape rounded-box --target-error 0.15 --warmup-runs 2 --measure-runs 10 --output results/local/surfel-box.json
cargo run --release --bin geometry-benchmark -- --shape capsule --target-error 0.15 --warmup-runs 2 --measure-runs 10 --output results/local/surfel-capsule.json
```

The byte counts describe the surfel vector and converted Pixel vector only; they do not include allocator metadata, field-program storage, or temporary octree/traversal allocations. These results measure CPU generation and conversion, not render throughput or visual quality. Compare target-error sweeps and inspect rendered output before drawing performance conclusions.

**Validation status:** the user subsequently ran the pre-coverage benchmark revision successfully for all three fixtures; see section 12.8 for those reported results. The new directed coverage calculation and its regression tests were added afterward and still require local validation.

### 12.7 Directed reference-surface coverage diagnostic

The geometry benchmark now emits schema version 2 with a separate coverage pass. It generates a deterministic quasi-uniform reference set using a Fibonacci/golden-angle direction sequence, then locates each reference point by 32-step radial bisection against the analytic fixture field. This is valid for the current convex fixtures, which contain the local origin. Coverage evaluation is performed after the timed generation runs and is excluded from `generation_ms`.

For each reference point, the benchmark measures distance to the nearest generated surfel center. JSON reports mean, median, p95, and maximum directed distance, the fraction of reference points within `target_error`, and maximum distance divided by `target_error`.

**Interpretation limits:** this is a deterministic *directed sampled coverage diagnostic*, not a symmetric Hausdorff-distance estimate or a formal completeness guarantee. The reference samples are finite, and radial reference generation assumes a convex origin-containing fixture. The metric can expose broad gaps on the current sphere, rounded-box, and capsule fixtures; it does not establish coverage for arbitrary non-convex CSG fields, thin features, disconnected components, or surfaces that do not enclose the origin. Maximum surface residual and coverage distance answer different questions and must both be retained.

Use `--reference-samples 2048` to set the reference resolution. Suggested quality sweep:

```powershell
$errors = @(0.18, 0.15, 0.08, 0.04)
foreach ($error in $errors) {
    cargo run --release --bin geometry-benchmark -- --shape sphere --target-error $error --warmup-runs 2 --measure-runs 10 --reference-samples 2048 --output "results/local/sphere-$error.json"
    cargo run --release --bin geometry-benchmark -- --shape rounded-box --target-error $error --warmup-runs 2 --measure-runs 10 --reference-samples 2048 --output "results/local/box-$error.json"
    cargo run --release --bin geometry-benchmark -- --shape capsule --target-error $error --warmup-runs 2 --measure-runs 10 --reference-samples 2048 --output "results/local/capsule-$error.json"
}
```

Compare generation time, surfel count/vector capacity, and directed coverage metrics across equal fixture/error targets. Keep the same reference sample count for all rows. Do not treat `within_target_error_fraction` as pass/fail until a coverage threshold is agreed from actual visual needs.


### 12.8 User-reported pre-coverage benchmark results

The user reports that all checks and tests passed on the pre-coverage benchmark revision. The release benchmark completed for each fixture with two warmup runs and ten measured runs at `target_error = 0.15`:

| Shape | Mean generation ms | Median ms | p95 ms | Surfels | Surfel vector capacity | Max residual |
|---|---:|---:|---:|---:|---:|---:|
| Sphere | 88.81 | 88.00 | 103.39 | 5,958 | 256 KiB | 6e-8 |
| Rounded box | 187.69 | 186.33 | 203.44 | 6,690 | 256 KiB | 6e-8 |
| Capsule | 39.08 | 38.68 | 42.97 | 2,058 | 128 KiB | 9e-8 |

The surfel record size is 32 bytes; the legacy Pixel record is 36 bytes. These allocation values are vector capacities only and exclude allocator metadata, field-program storage, and temporary traversal memory. This benchmark pass did not include the reference-surface coverage metrics introduced in section 12.7.

The benchmark emitted dead-code warnings for geometry operations that this standalone binary does not directly call. A narrowly scoped allowance was added to the benchmark's imported geometry module. The coverage additions and this warning-scope adjustment are newer than the reported local run and remain pending a local compile/test rerun.


### 12.9 User-reported schema-v2 coverage benchmark results

The user ran the schema-v2 release benchmark for all three fixtures with two warmup runs, ten measured runs, and 2,048 reference surface samples at `target_error = 0.15`:

| Shape | Mean generation ms | Median ms | p95 ms | Surfels | Coverage mean | Coverage p95 | Coverage max | Within target |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Sphere | 104.47 | 93.05 | 163.67 | 5,958 | 0.01899 | 0.03149 | 0.04168 | 100% |
| Rounded box | 195.14 | 189.76 | 235.99 | 6,690 | 0.01786 | 0.02853 | 0.03720 | 100% |
| Capsule | 44.80 | 42.76 | 53.08 | 2,058 | 0.01913 | 0.03144 | 0.04200 | 100% |

All 2,048 sampled reference points for each fixture were within the requested 0.15 distance. The largest observed nearest-surfel distance was 0.04200 (28.0% of the target). Maximum field residuals remained between approximately 6e-8 and 9e-8.

This is encouraging evidence for these three convex fixtures at this sampling setting, not a general coverage guarantee. Coverage is directed from a finite reference set to surfel centers. The sphere generation timing varied noticeably versus the earlier pre-coverage run, so a regression should not be inferred from that single ten-run batch; the added coverage computation occurs after the timed sample generation.

### 12.10 Adversarial sampler tests

Added four tests to probe cases not represented by the original three convex fixtures:

- **Disconnected components:** union of two separated spheres; verifies both material IDs and reference coverage on both surfaces.
- **Thin feature:** narrow capsule; verifies that the small cross-section survives adaptive subdivision and that cylindrical reference points are covered.
- **CSG intersection:** lens formed by intersecting two spheres; verifies coverage of both contributing surface patches and material propagation.
- **Close parallel surfaces:** thin subtractive spherical shell; verifies both inner and outer zero surfaces are sampled and covered.

These tests are intended to expose limitations in cell rejection, edge intersection, projection fallback, and deduplication. They have been committed but are not yet locally validated. A failure should be treated as a sampler defect to investigate, not weakened by relaxing tolerances without geometric justification.


### 12.11 User-reported adversarial test validation

The user ran the three test binaries after adding the four adversarial sampler tests. All passed:

| Test binary | Passed |
|---|---:|
| `perfectengine` | 32 |
| `perfectengine-benchmark` | 24 |
| `geometry-benchmark` | 23 |

The `perfectengine` count includes the four new sampler tests for disconnected unions, thin capsules, CSG intersections, and thin subtractive shells. The 23 geometry-benchmark tests include the geometry module's tests compiled through the standalone benchmark target. These are user-reported test results; this handback did not include a fresh `cargo check --all-targets` output or updated release benchmark timings after the adversarial tests.


### 12.12 Reproducible local quality sweep

Added `scripts/benchmark-geometry-sweep.ps1` for the next quality/cost comparison. From the repository root, run:

```powershell
.\scripts\benchmark-geometry-sweep.ps1
```

The script builds the release benchmark once, then runs the three fixtures at target errors 0.18, 0.15, 0.08, and 0.04 (12 runs total by default). It uses two warmups, ten measured runs, and 2,048 reference samples. It writes one JSON file per run plus `summary.csv` under `results/local/geometry-sweep`. The output directory is ignored by Git.

Optional parameters allow changing the target-error list, fixture list, warmup/measurement counts, reference sample count, and output directory. The user successfully executed the revised script for all 12 runs; the measured results are recorded in section 12.14.


### 12.13 User-reported quality-sweep results and octree threshold analysis

The user executed the original 12-run sweep at target errors 0.30, 0.20, 0.15, and 0.10. All 12 benchmark runs completed and the script produced the JSON result set and `summary.csv`.

The default sampling bounds are a 3 × 3 × 3 cube, whose root diagonal is `sqrt(27) = 5.1961524`. Eight-way octree subdivision halves the cell diagonal at each depth. The relevant retained-leaf diagonals are therefore:

| Subdivision depth | Leaf diagonal |
|---:|---:|
| 5 | 0.16237976 |
| 6 | 0.08118988 |
| 7 | 0.04059494 |
| 8 | 0.02029747 |

Because subdivision stops when the cell diagonal is less than or equal to `target_error`, the original sweep exercised only two distinct cell-size levels:
- `0.30` and `0.20` both stop at depth 5.
- `0.15` and `0.10` both stop at depth 6.

This explains the broad plateaus. The target also affects the deduplication bin width (`target_error * 0.25`), so surfel counts can still vary within a shared octree depth. Smaller nominal targets do not necessarily produce a strictly larger surfel count because the spatial-bin alignment and sample positions change.

The important quality/cost transition is between depth 5 and depth 6. From target 0.20 to 0.15, coverage p95 improves by approximately 47–50% for the three fixtures, while generation time rises by roughly 3.5× for the sphere, 5.0× for the rounded box, and 3.6× for the capsule. This is a substantial quality improvement at a clear computational cost.

The next nominal tightening, 0.15 to 0.10, remains at depth 6. Coverage changes little:
- Sphere p95: 0.03149 to 0.03012; maximum: 0.04168 to 0.04041.
- Rounded box p95: 0.02853 to 0.02856; maximum: 0.03720 to 0.03729 (effectively unchanged/slightly worse).
- Capsule p95: 0.03144 to 0.03044; maximum: 0.04200 to 0.03947.

Accordingly, the original data does not justify a general recommendation to use target 0.10 over 0.15. For these fixtures and this sampler configuration, 0.15 is a sensible provisional operating point; the depth-7/8 runs are needed to map the next quality/cost transitions rather than interpolating between nominal tolerances that share a depth.

Updated `scripts/benchmark-geometry-sweep.ps1` defaults to `0.18, 0.15, 0.08, 0.04`, which should exercise depths 5, 6, 7, and 8 respectively under the current default bounds. Its summary now includes `MaximumLeafDiagonal` so the effective spatial scale is explicit. The updated script has not yet been executed locally.


Original sweep measurements (all runs reported 100% of the 2,048 reference samples within their nominal target):

| Shape | Target | Mean ms | Surfels | Coverage p95 | Coverage max |
|---|---:|---:|---:|---:|---:|
| Sphere | 0.30 | 20.25 | 1,470 | 0.06195 | 0.08106 |
| Sphere | 0.20 | 21.77 | 1,710 | 0.06057 | 0.08267 |
| Sphere | 0.15 | 75.35 | 5,958 | 0.03149 | 0.04168 |
| Sphere | 0.10 | 82.94 | 6,918 | 0.03012 | 0.04041 |
| Rounded box | 0.30 | 41.36 | 1,582 | 0.05690 | 0.07589 |
| Rounded box | 0.20 | 35.26 | 1,604 | 0.05682 | 0.07589 |
| Rounded box | 0.15 | 175.34 | 6,690 | 0.02853 | 0.03720 |
| Rounded box | 0.10 | 190.05 | 6,516 | 0.02856 | 0.03729 |
| Capsule | 0.30 | 12.06 | 538 | 0.06142 | 0.07866 |
| Capsule | 0.20 | 10.77 | 650 | 0.05892 | 0.07462 |
| Capsule | 0.15 | 38.69 | 2,058 | 0.03144 | 0.04200 |
| Capsule | 0.10 | 37.19 | 2,358 | 0.03044 | 0.03947 |

The timing anomalies in the coarse rounded-box and capsule pairs are small absolute differences and should be treated as run-to-run noise, not evidence that a tighter tolerance is intrinsically faster. The strong depth-5 to depth-6 increase is consistent across all three fixtures.


### 12.14 User-reported four-level quality/cost sweep

The user executed the revised 12-run sweep at target errors `0.18, 0.15, 0.08, 0.04`. All runs completed successfully. Each target selected a distinct octree leaf diagonal, and all runs reported 100% of the 2,048 sampled reference points within the nominal target.

| Shape | Target | Leaf diagonal | Mean generation ms | Surfels | Coverage p95 | Coverage max |
|---|---:|---:|---:|---:|---:|---:|
| Sphere | 0.18 | 0.16237976 | 21.85 | 1,674 | 0.06014 | 0.07826 |
| Sphere | 0.15 | 0.08118988 | 81.89 | 5,958 | 0.03149 | 0.04168 |
| Sphere | 0.08 | 0.04059494 | 317.15 | 23,634 | 0.01576 | 0.02495 |
| Sphere | 0.04 | 0.02029747 | 1,368.99 | 94,110 | 0.00793 | 0.01138 |
| Rounded box | 0.18 | 0.16237976 | 34.61 | 1,626 | 0.05675 | 0.07589 |
| Rounded box | 0.15 | 0.08118988 | 189.82 | 6,690 | 0.02853 | 0.03720 |
| Rounded box | 0.08 | 0.04059494 | 599.24 | 25,626 | 0.01438 | 0.02026 |
| Rounded box | 0.04 | 0.02029747 | 2,197.47 | 101,840 | 0.00708 | 0.01014 |
| Capsule | 0.18 | 0.16237976 | 10.89 | 640 | 0.05916 | 0.07462 |
| Capsule | 0.15 | 0.08118988 | 45.43 | 2,058 | 0.03144 | 0.04200 |
| Capsule | 0.08 | 0.04059494 | 198.45 | 8,130 | 0.01592 | 0.02144 |
| Capsule | 0.04 | 0.02029747 | 808.67 | 34,198 | 0.00759 | 0.01022 |

#### Scaling interpretation

Each step halves the actual leaf diagonal. Across the three fixtures, coverage p95 also approximately halves at every step (ratios of successive p95 values range from 0.477 to 0.531). This is a highly regular quality response for these analytic fixtures.

The generation-time multiplier for each successive level is:
- Sphere: 3.75×, 3.87×, 4.32×.
- Rounded box: 5.48×, 3.16×, 3.67×.
- Capsule: 4.17×, 4.37×, 4.07×.

The 0.04 target therefore costs roughly 37–63× the 0.18 run, depending on shape, while reducing p95 coverage distance by approximately 7.2–8.0×. The finest setting is useful as a high-quality reference, but its 0.8–2.2 second generation times and roughly 1.0–3.1 MiB of raw 32-byte surfel payload (count × record size, excluding vector spare capacity and all other allocations) make it a poor default for frequently regenerated geometry on the tested CPU.

The intermediate 0.08 level costs about 9–17× the 0.18 run and roughly halves p95 coverage again. Whether that improvement is worth the cost depends on projected object size and pixel footprint; this benchmark does not yet model screen-space error or render quality.

#### Provisional decision

- Keep `0.15` as the current practical CPU prototype setting for ordinary objects pending visual tests.
- Use `0.08` when closer surface fidelity is visibly needed and generation can be cached.
- Retain `0.04` as a high-quality offline/reference setting rather than a general default.
- Do not use these values as universal constants. A future sampler should derive its target from world-to-screen scale, projected surfel footprint, curvature, and a memory/time budget.

The coverage measure remains finite and directed from the reference surface points to nearest surfel centers. It is not a formal Hausdorff bound and the current benchmark fixtures remain analytic convex primitives.

**Validation update:** the user reports that the revised sweep script completed all 12 runs and produced its JSON files and CSV summary. The previously reported three test-binary counts (32, 24, 23) remain the latest test handback; a fresh `cargo check --all-targets` on the new sweep-script commit has not yet been reported.


### 12.15 Projection-aware sampler configuration

Added SamplerConfig::for_screen_error(max_leaf_diagonal_pixels, max_pixels_per_world_unit). It converts a projected leaf-diagonal budget into the world-space target_error used by the existing sampler, and rejects non-finite, non-positive, overflowed, or underflowed inputs. Two tests cover the conversion and invalid cases.

The helper is deliberately renderer-independent: the caller must supply a conservative maximum projection scale over the complete object's depth range. It does not infer camera state, transforms, or bounds.

Projection audit of the existing renderer:
- CPU renderer: scale_factor = view_state.scale / (view_state.camera_z - view_state.ref_z), constant for all points in the frame.
- WGPU projection shader: scale_factor = uniforms.scale / (uniforms.camera_z - positioned_pixel.z), depth-dependent for every point.
- Both expand a Pixel by ceil(scale_factor * pixel.size_factor). The surfel adapter maps the support diameter (twice the surfel radius) to Pixel.size_factor.

For positive scale and positive z_offset, accepted WGPU points satisfy camera_z - positioned_pixel.z >= z_offset. Therefore scale / z_offset is a conservative upper bound on projected pixels per world unit for the current WGPU projection path. The CPU path instead uses the fixed camera_z - ref_z denominator. These formulas are not equivalent; this is a pre-existing CPU/GPU projection difference and must remain an explicit qualification item. A single screen-space quality setting cannot be assumed to match both renderers until that difference is resolved or both paths receive projection-specific limits.

For an object whose local coordinates map to world coordinates with scale s, the supplied maximum projection scale must include that transform (multiply the camera's pixel/world scale by the largest relevant world-units-per-local-unit factor). Rotation preserves this scale; non-uniform object scale requires a conservative maximum-axis factor. The screen-space helper itself only accepts the final pixels-per-world-unit bound.

This is a configuration primitive only. No ViewState integration, automatic LOD selection, projected curvature estimator, or GPU surfel path has been added. The two new tests and all-target build need a fresh local validation.


### 12.16 User-reported screen-space helper validation

The user reports all latest local checks and tests passed after adding `SamplerConfig::for_screen_error`. Expected/latest counts are:
- `cargo test --bin perfectengine`: 34 passed.
- `cargo test --bin perfectengine-benchmark`: 24 passed.
- `cargo test --bin geometry-benchmark`: 25 passed.

The new screen-space conversion and invalid-input tests are therefore included in the passing engine and geometry-benchmark suites. The latest message did not include a fresh `cargo check --all-targets` transcript; retain that distinction.



### 12.17 CPU-rendered Pixel-reference comparison

The geometry benchmark now has an opt-in rendered comparison mode. It compiles the production `src/graphics/cpu_renderer.rs` and `operations.rs` into a small local module shim, then calls the existing `render_cpu_frame` function directly. It does not create an SDL window, initialize WGPU, or modify the production renderer.

The comparison uses two point sets through the same legacy `Pixel` raster path:

1. A dense analytic reference surface generated by deterministic radial bisection (65,536 reference points by default), represented as one-pixel legacy `Pixel` samples.
2. The adaptive surfels converted through `SamplingResult::to_pixels`, preserving the current adapter's diameter-to-`size_factor` mapping.

Both use the same CPU camera, projection, depth test, lighting, framebuffer dimensions, and white material. Defaults are 512 × 512 pixels, 64 projected pixels per world unit, one warmup render, and three measured renders. The comparison measures the CPU raster function only; SDL texture upload, presentation/vsync, and GPU behavior are intentionally excluded.

The JSON schema is now version 3 and includes an optional `render_comparison` object with:
- reference and surfel render timings (mean, median, p95, maximum);
- reference and surfel opaque pixel counts;
- mask intersection/union and intersection-over-union (IoU);
- reference recall and surfel precision;
- byte-level mean absolute error, maximum byte error, and differing-byte count;
- output paths for reference, surfel, and difference PNG images.

The difference PNG uses black for identical pixels, red for reference-only coverage, blue for surfel-only coverage, and yellow for pixels opaque in both images but with differing color bytes. The reference surface is a deterministic analytic point-sample proxy, not a captured legacy Gmsh asset; this isolates geometry sampling and the Pixel adapter while holding the renderer constant. The test does not compare oriented surfel shading because the legacy Pixel path has no normal input.

Example single-fixture comparison from the repository root:

```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 10 --render-comparison --render-output results/local/render-comparison/sphere-0.15 --output results/local/render-comparison/sphere-0.15.json
```

Equivalent runs can be made for `rounded-box` and `capsule`, and at other target errors. The quality-sweep runner supports opt-in rendered comparisons for all 12 combinations:

```powershell
.\scripts\benchmark-geometry-sweep.ps1 -RenderComparison
```

This writes PNG triplets under `results/local/geometry-sweep/render` and adds rendered IoU/recall/precision and render timings to `summary.csv`. It is intentionally opt-in because the dense reference rendering adds work to each run.

Three new geometry-benchmark tests cover mask metrics, one-pixel reference support sizing, and invocation of the production CPU projection function without an SDL window. The new test harness and graphics shim are committed but have not yet been locally compiled or executed.


The user subsequently confirmed that the projection-aware helper validation passed, including the all-target check. The rendered comparison harness added after that handback is a newer, unvalidated revision.


### 12.18 User-reported first CPU-render comparison

The user ran the schema-v3 sphere comparison at target error 0.15, 512 × 512, 64 pixels per world unit, 65,536 analytic reference samples, two generation warmups, ten generation measurements, one render warmup, and three render measurements.

Generation remained consistent with the previous sphere runs:
- 5,958 surfels; mean generation 82.41 ms; maximum surface residual 6e-8.
- 2,048-point geometric coverage: mean 0.01899, p95 0.03149, max 0.04168; 100% within target.

The actual legacy CPU rasterizer produced:
- Reference silhouette: 13,085 opaque pixels.
- Surfel silhouette: 14,246 opaque pixels.
- Intersection: 13,021 pixels; union: 14,310 pixels.
- Mask IoU: 0.909923 (90.99%).
- Reference recall: 0.995109 (99.51%).
- Surfel precision: 0.914011 (91.40%).
- Mean absolute byte error: 1.2539; maximum byte error: 255.
- Reference raster mean: 46.44 ms; surfel raster mean: 41.09 ms.

Interpretation: the surfel image recovers nearly all reference-covered pixels but adds more footprint outside the reference silhouette. The candidate has 1,161 more opaque pixels than the reference, with 1,225 candidate-only pixels and 64 reference-only pixels. This is consistent with the current surfel support diameter being tied to the retained octree leaf diagonal and rasterized as a screen-aligned square. It suggests testing footprint calibration and overlap before increasing point density. It does not yet prove that the surfel image looks better or worse perceptually: byte MAE is dominated by differing coverage and max error 255 indicates some fully different channel values.

These timings are CPU raster-function timings only, not full SDL presentation or GPU frame timings. The comparison uses a deterministic 65,536-point analytic surface proxy, not the existing Gmsh asset or a captured legacy frame. The three generated PNG paths are:
- `results/local/render-comparison/sphere-0.15/sphere-reference.png`
- `results/local/render-comparison/sphere-0.15/sphere-surfel.png`
- `results/local/render-comparison/sphere-0.15/sphere-difference.png`

The user-reported `cargo check --all-targets` exposed that Cargo auto-discovers every `.rs` file directly under `src/bin` as a binary. The CPU renderer shim had been placed at that level, so it was compiled as a separate crate and could not resolve the benchmark's `crate::types`. The shim is now moved to `src/bin/geometry_benchmark_graphics/mod.rs`, which is included as a nested module from `geometry-benchmark.rs`; the old top-level helper file is deleted. The benchmark test's unused `FieldProgram` import was also removed. The user successfully built and ran the release geometry benchmark on the prior revision; the corrected nested-module layout still requires a fresh all-target check and test run.


### 12.19 CPU render surfel-footprint calibration sweep

The geometry benchmark's opt-in CPU render comparison now accepts a comma-separated list of multiplicative surfel footprint scales:

```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 10 --render-comparison --render-footprint-scales 0.5,0.65,0.8,1.0 --render-output results/local/render-comparison/sphere-footprint --output results/local/render-comparison/sphere-footprint.json
```

The reference render is generated once. Each candidate scale starts from an uncorrected diameter-to-`Pixel.size_factor` conversion and applies only the requested absolute footprint multiplier; positions, colors, IDs, surfel locations, generation parameters, projection, depth, and lighting remain unchanged. The benchmark deliberately bypasses the production default so the recorded sweep values remain absolute and reproducible.

The schema-v4 `render_comparison` object contains a `footprint_sweep` array. Each entry reports the scale, CPU raster timing, opaque candidate pixels, intersection/union, mask IoU, reference recall, candidate precision, byte-error metrics, and candidate/difference PNG paths. One reference PNG is shared by all scales. Output filenames encode the scale and its f32 bit pattern to avoid collisions between nearby values.

The scale parser rejects empty, non-finite, non-positive, and duplicate values. Tests cover parsing and verify that applying a footprint scale changes only `Pixel.size_factor`. Two tests were added to `geometry-benchmark`; expected local geometry-benchmark count is now 33, pending the user's next validation run.

User-reported results from sphere, rounded-box, and capsule at 512 × 512 and 64 pixels per world unit support a single provisional legacy-adapter default of **0.65**, chosen with a recall-first priority. It gives more than 99% reference recall on all three fixtures: sphere IoU 94.25% (recall 99.24%, precision 94.93%), rounded-box IoU 91.52% (recall 99.90%, precision 91.60%), and capsule IoU 91.73% (recall 99.45%, precision 92.20%). Scale 0.50 has a slightly higher unweighted mean IoU, but drops sphere and capsule recall to about 96.3%. Rounded-box alone favors 0.50; per-shape scales are not justified by three simple analytic fixtures.

`SamplingResult::to_pixels` now applies `LEGACY_PIXEL_FOOTPRINT_SCALE = 0.65`. The explicit `to_pixels_with_footprint_scale` method supports validated overrides for tests and controlled comparisons. This is a provisional calibration for the legacy CPU square-splat path, not a correction for the WGPU renderer or a claim that a square footprint is equivalent to an oriented surfel disk. The benchmark continues to evaluate absolute scales from an uncorrected baseline.

### 12.20 Calibrated legacy surfel footprint

The three-fixture CPU render sweep supports **0.65** as the single provisional multiplier for the existing legacy `Pixel` adapter. This is a recall-first choice, not the maximum-mean-IoU choice: 0.50 has marginally higher unweighted mean IoU, but its sphere and capsule recall are only about 96.3%. At 0.65, all three fixtures exceed 99% recall while avoiding per-shape tuning.

`SamplingResult::to_pixels` applies the public `LEGACY_PIXEL_FOOTPRINT_SCALE` constant. Callers that need a controlled comparison can use `to_pixels_with_footprint_scale`, which rejects non-finite and non-positive scales. The render benchmark explicitly requests an uncorrected scale-1.0 base before applying its absolute sweep values, so its historical `0.50/0.65/0.80/1.00` results retain their original meaning after the production default changes.

This choice is deliberately limited to the legacy CPU square-splat adapter. It has not been validated against the WGPU projection path, different camera depths, or oriented-disk surfel shading. It should not be treated as a universal surfel footprint law.

The benchmark's unused `RenderDifference::reference_opaque_pixels` member was removed; the reference count remains in the top-level render-comparison output and is still used to calculate recall.

### 12.21 Flattened implicit-field instruction stream

Added a compile-once `FieldProgram::compile()` path that lowers the recursive authoring tree into a post-order instruction stream. The first version covers sphere, rounded box, capsule, union, intersection, difference, and nested translation/rotation/uniform-scale transforms.

Each record is a fixed **64-byte, 16-byte-aligned** structure: opcode, material ID, reserved words, and three `vec4<f32>`-compatible parameter blocks. The record has a direct byte view for a future WESL storage buffer. Opcode values are explicit and stable within this prototype. Compile-time analysis records the maximum value-stack and transform-stack depths. The CPU interpreter exposes a reusable workspace sized to those bounds, so repeated queries can clear and reuse the preallocated stacks without per-query heap allocation. A convenience sample method remains available for one-off queries.

The expression tree remains the authoring and correctness reference. A new parity test samples a composed CSG field with nested transforms and compares value, material, distance-quality classification, and Lipschitz bound across a 315-point query grid. It also checks record size/alignment, byte length, stack depths, and non-finite query rejection.

This is a CPU bytecode prototype and layout contract only. No WESL evaluator, shader-side stack implementation, GPU upload path, instruction serialization/versioning, or performance win has yet been established. Local compile/test validation is required before proceeding to a shader prototype.

### 12.22 Tree-versus-flat field query benchmark

The flat interpreter now supports `sample_with_workspace`, with a caller-owned scratch workspace sized from compile-time stack-depth analysis. The one-shot `sample` method remains as a convenience wrapper, while hot paths can reuse the workspace and avoid repeated vector allocations.

The geometry benchmark has an opt-in `--field-query-comparison` mode. It evaluates identical deterministic low-discrepancy points throughout the configured query volume against both the recursive expression tree and the flattened interpreter. The benchmark runs the selected primitive fixture plus a fixed composite fixture that combines sphere, rounded-box, capsule, union, difference, and nested transforms. Query ordering is alternated between measured runs to reduce order-related timing bias.

Example:

```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 5 --field-query-comparison --field-query-count 65536 --field-query-warmup-runs 2 --field-query-measure-runs 10 --output results/local/field-query/sphere.json
```

Repeat with `--shape rounded-box` and `--shape capsule`. The JSON schema is now version 5 and includes compile time, instruction count and storage bytes, stack depths, tree and flat query timing distributions, flat query throughput, speedup ratio, and a checksum-equivalence flag. The checksum guard also runs during warmups and the benchmark test exercises the composite fixture.

These are CPU measurements. The flat interpreter uses reusable scratch buffers; the recursive reference uses its call stack. The query generator and benchmark overhead are outside the timed loops. Compilation cost is reported separately and must be amortized across the intended number of evaluations before claiming a net win. No performance result is assumed until the user runs the release benchmark on the target machine.

New geometry-benchmark tests verify deterministic bounded query points and tree/flat output equivalence for the composite fixture. Current expected local test counts are 36 (`perfectengine`), 24 (`perfectengine-benchmark`), and 37 (`geometry-benchmark`); the new benchmark tests and workspace changes still require local validation.

### 12.23 User-reported tree-versus-flat CPU query benchmark

The user completed the release comparison with 65,536 deterministic low-discrepancy volume queries, two warmups, and ten measured runs for each evaluator. All primitive and composite checksums matched.

| Fixture | Tree mean ms | Flat mean ms | Flat speedup vs tree | Compile ms | Flat bytes |
|---|---:|---:|---:|---:|---:|
| Sphere | 2.10870 | 3.82489 | 0.5513× | 0.0240 | 64 |
| Rounded box | 2.17684 | 3.70614 | 0.5874× | 0.0130 | 64 |
| Capsule | 2.85278 | 4.52952 | 0.6298× | 0.0139 | 64 |
| Composite CSG/transforms (run alongside sphere) | 39.55106 | 38.49083 | 1.0275× | 0.0080 | 960 |
| Composite CSG/transforms (run alongside rounded box) | 42.10067 | 45.19416 | 0.9316× | 0.0059 | 960 |
| Composite CSG/transforms (run alongside capsule) | 44.98663 | 41.84840 | 1.0750× | 0.0115 | 960 |

The tree evaluator is consistently faster for individual primitive queries (the flat interpreter is about 1.6–1.8× slower). Composite results straddle parity: two flat runs are modestly faster and one is modestly slower. This does not establish a reliable CPU speed advantage. The compile cost and storage footprint are negligible for these fixtures, but that is not enough to justify replacing the direct recursive CPU reference. Keep the reusable flat interpreter as a correctness-checked portable execution representation, not as a claimed CPU optimization.

### 12.24 Isolated WGPU implicit-field query prototype

Added `src/graphics/field_query_shader.wesl`, compiled through the existing WESL build step. It interprets the 64-byte `FieldInstruction` records and evaluates one field query per GPU invocation. Bindings provide the instruction stream, query positions, output samples, and instruction/query counts. Its operation semantics mirror the CPU tree and flat evaluators for sphere, rounded box, capsule, union, intersection, difference, and nested uniform transforms.

The experimental kernel uses a 64-thread workgroup and bounded per-invocation scratch arrays (value stack depth 16, transform depth 8). The benchmark refuses programs that exceed those limits rather than silently overflowing. The 16-byte query, result, and parameter records are laid out for matching WGSL storage/uniform records. The shader does not replace or alter any production renderer pipeline.

The geometry benchmark now accepts `--gpu-field-query-comparison`. For both the selected primitive fixture and a fixed composite CSG/transform fixture, it uploads the compiled instructions and deterministic query volume to a Vulkan adapter, dispatches the compute kernel, reads back all results, and compares every value, material ID, Lipschitz bound, and distance-quality code against the recursive CPU tree. JSON reports adapter/driver identity, field compile time, pipeline/setup time, workgroup and storage sizes, dispatch-plus-device-wait timings, throughput, error maxima, mismatch counts, and checksum/parity status.

Example:

```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 5 --gpu-field-query-comparison --gpu-query-count 65536 --gpu-query-warmup-runs 2 --gpu-query-measure-runs 10 --output results/local/field-query-gpu/sphere.json
```

Repeat for `rounded-box` and `capsule`. `dispatch_wait_ms` is host-observed command-encoding/submission plus device-wait time, not a GPU timestamp-query measurement. Pipeline/setup and field compilation are reported separately; output readback and parity verification are outside the dispatch timing.

#### User-reported GPU qualification — GTX 650 / Vulkan

The user reports that the latest `cargo check --all-targets` and all three test binaries are green, and completed the release GPU query benchmark on an NVIDIA GeForce GTX 650 using Vulkan. Each of the three primitive runs evaluated 65,536 deterministic low-discrepancy queries for both its selected primitive and the same 15-instruction composite CSG/transform fixture. Each case used two warmups and ten measured dispatches across 1,024 workgroups.

| Selected fixture | Primitive mean dispatch + wait ms | Primitive M queries/s | Composite mean dispatch + wait ms | Composite M queries/s |
|---|---:|---:|---:|---:|
| Sphere | 1.07513 | 60.96 | 1.87894 | 34.88 |
| Rounded box | 1.08372 | 60.47 | 1.70329 | 38.48 |
| Capsule | 1.02952 | 63.66 | 1.79469 | 36.52 |

Correctness results across all six cases:
- All checksums matched the recursive CPU evaluator.
- Maximum absolute field-value error was between 0.000000238 and 0.000000954.
- Maximum Lipschitz-bound error was zero.
- Material mismatches: zero.
- Distance-quality mismatches: zero.

Field compilation measured 0.0054–0.0086 ms. Pipeline/device setup was reported separately and varied from approximately 314 ms to 1,333 ms; it is not included in the dispatch timings above. These dispatch values remain host-observed command-encoding/submission plus device-wait timings, not GPU timestamp-query measurements.

This qualifies the WESL kernel's runtime compilation, Vulkan execution, buffer layout, bounded stacks, and sample-by-sample semantics on the user's GTX 650. It is a functional prototype qualification, not a production integration or a cross-device performance claim. The production renderer remains unchanged, and the flat program is still not established as a CPU optimization.


### 12.25 Uniform sampled-SDF baseline

Added `src/geometry/sampled_sdf.rs` as a conventional regular-grid baseline. It samples the source `FieldProgram` at a configurable number of nodes per axis and uses trilinear interpolation for in-domain queries. The grid stores one `f32` scalar per node; it does not store normals, materials, a conservative step bound, or mesh connectivity. For CSG fixtures, the source values may already be approximate signed distances, and interpolation adds a further approximation. This baseline must not be treated as a formally conservative SDF.

The geometry benchmark adds `--sampled-sdf-comparison`, with configurable `--sdf-resolutions`, query count, warmups, and measured runs. For the selected primitive and the fixed composite CSG/transform fixture, it reports:
- grid construction time, sample count, scalar payload bytes, and vector allocation capacity;
- recursive field-query and trilinear-grid-query timing distributions and throughput;
- checksum delta and mean-absolute, RMS, p95, and maximum scalar interpolation error.

The query set is deterministic and spans the same bounded volume for both evaluators. The comparison intentionally separates grid build cost from steady-state query cost. It does not claim equal surface quality or include a marching-cubes/mesh-extraction stage; it is the scalar-storage/query baseline against which the field representation can be judged. The existing legacy CPU renderer comparison remains the separate visual-control measurement.

Example:
```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 5 --sampled-sdf-comparison --sdf-resolutions 32,64,128 --sdf-query-count 65536 --sdf-query-warmup-runs 2 --sdf-query-measure-runs 10 --output results/local/phase3-final/sphere.json
```

Repeat for rounded-box and capsule. Each run also samples the composite CSG/transform fixture at every selected resolution. JSON schema version is now 7.

### 12.26 Versioned procedural surfel cache and update strategy

Added `src/geometry/cache.rs` with `ProceduralGeometry`. The object owns its current `FieldProgram`, a monotonically increasing field revision, and an optional sampled-surface cache. Cache identity consists of field revision, local bounds, and the complete `SamplerConfig`.

Replacing a field increments the revision. A cached result whose inputs no longer match is marked stale and is never returned by `cached_surfels`. Bounds or sampler-setting changes also make it stale. Rebuilds are transactional: the sampler builds into a temporary result, and the cache is replaced only after successful completion. A failed rebuild therefore cannot expose partially generated or out-of-date geometry. The current policy is deliberately whole-object invalidation/rebuild; fine-grained CSG subtree or spatial-chunk invalidation is deferred until profiling shows it is necessary.

The geometry benchmark adds `--cache-update-comparison`. It first builds a cache, then varies one primitive parameter across measured revisions, recording the O(1) field-replacement/invalidation timing separately from full surfel rebuild time, output counts, and payload size. The benchmark asserts that stale data is unavailable between replacement and successful rebuild. Unit tests cover field replacement, bounds/config changes, and failed-rebuild behavior.

Example:
```powershell
cargo run --release --bin geometry-benchmark -- --shape sphere --target-error 0.15 --warmup-runs 2 --measure-runs 5 --cache-update-comparison --cache-update-measure-runs 5 --output results/local/phase3-final/sphere-cache.json
```

### 12.27 Additional surfel-normal qualification

Added explicit orientation checks for rounded-box faces/corners, capsule radial surfaces, disconnected CSG union components, CSG intersection patches, and both sides of a thin subtractive shell. The shell assertions distinguish outward normals on the exterior from inward-facing normals on the cavity surface. The user reports the full final test batch passed.

### 12.28 Consolidated local validation — passed 2026-12-17

The user ran the consolidated validation entry point after pulling the final implementation:

```powershell
git pull --ff-only
.\\scripts\\validate-phase3.ps1
```

The user reports that all steps passed: `cargo check --all-targets`, `cargo test --bin perfectengine`, `cargo test --bin perfectengine-benchmark`, `cargo test --bin geometry-benchmark`, and the release sampled-grid/cache-update runner for sphere, rounded-box, and capsule.

#### Sampled-grid versus adaptive surfel measurements

Each field was tested on a shared 65,536-point deterministic volume query set. Grid resolutions are node counts per axis. Grid payloads contain one `f32` per sample: 32³ = 128 KiB, 64³ = 1 MiB, and 128³ = 8 MiB. The table below records the reported means and measured speedup (source-tree query time divided by sampled-grid query time).

| Fixture | Resolution | Grid build ms | Grid query ms | Grid speedup vs tree | Mean absolute field error |
|---|---:|---:|---:|---:|---:|
| Sphere | 32³ | 1.109 | 6.546 | 0.235× | 0.00123843 |
| Sphere | 64³ | 5.345 | 7.229 | 0.171× | 0.00029977 |
| Sphere | 128³ | 47.750 | 12.656 | 0.083× | 0.00007375 |
| Rounded box | 32³ | 1.591 | 5.878 | 0.302× | 0.00137613 |
| Rounded box | 64³ | 7.504 | 9.904 | 0.179× | 0.00032911 |
| Rounded box | 128³ | 55.948 | 18.897 | 0.110× | 0.00008364 |
| Capsule | 32³ | 1.920 | 6.348 | 0.274× | 0.00123198 |
| Capsule | 64³ | 10.898 | 7.556 | 0.266× | 0.00029905 |
| Capsule | 128³ | 92.707 | 13.258 | 0.136× | 0.00007347 |

The sampled grid did not beat direct tree evaluation for these individual primitives: measured speedup was 0.083–0.302×. Increasing resolution improved mean absolute interpolation error by roughly 16–17× from 32³ to 128³, at the cost of 64× scalar storage and increasing build/query cost.

The same grid resolutions were tested against the shared composite CSG/transform fixture:

| Resolution | Grid build ms (range across three runs) | Grid query ms (range) | Grid speedup vs tree (range) | Mean absolute field error |
|---|---:|---:|---:|---:|
| 32³ | 13.686–14.749 | 5.701–7.060 | 4.311–4.948× | 0.00173804 |
| 64³ | 115.864–127.571 | 6.506–8.693 | 3.741–4.917× | 0.00043922 |
| 128³ | 888.817–1,090.943 | 14.138–15.632 | 2.090–2.194× | 0.00011112 |

This exposes the tradeoff: a sampled grid can make repeated composite queries materially cheaper, but its build cost becomes substantial at high resolution. It is not a universal replacement for the expression tree. A sensible future use is a cached acceleration representation for expensive composite fields when query reuse amortizes the build.

#### Surfel and cache-update measurements

| Fixture | Adaptive surfel generation mean ms | Surfels | Surfel allocation bytes | Whole-object rebuild mean ms |
|---|---:|---:|---:|---:|
| Sphere | 82.847 | 5,958 | 262,144 | 95.425 |
| Rounded box | 197.714 | 6,690 | 262,144 | 177.654 |
| Capsule | 40.248 | 2,058 | 131,072 | 43.317 |

The cache benchmark also confirmed field replacement invalidates the previous cache and rebuilds fresh output. Initial cache builds were 73.812 ms (sphere), 198.352 ms (rounded box), and 41.797 ms (capsule). The displayed summary does not include the separate invalidation latency column; the JSON artifacts retain the detailed `invalidation_ms` statistics.

The adaptive sampler is therefore most appropriate for cached geometry rather than regenerating every frame. Whole-object invalidation is simple and correct for this prototype; partial spatial/CSG invalidation should only be introduced if a later workload demonstrates that full rebuild latency is a bottleneck.

#### Qualification boundary

These are local measurements on the user's current machine and fixtures, not universal performance claims. Grid interpolation error is measured against the source field over the benchmark query set; it is not a Hausdorff surface-distance guarantee. The user confirmed the final validation runner completed successfully.

### 12.29 Phase 3 migration decision

**Decision: retain the hybrid as a separate experimental geometry/query architecture; do not migrate or replace the production Pixel/WESL renderer in Phase 3.**

Evidence supporting retention:
- the procedural expression-tree contract distinguishes exact primitive SDFs from approximate CSG distances and carries Lipschitz bounds;
- adaptive sampling produces deterministic, bounded surfel sets for the tested primitives and adversarial CSG fixtures;
- the legacy Pixel adapter has measured CPU silhouette overlap and a recall-first footprint calibration;
- the flattened field program has sample-by-sample parity with the tree evaluator;
- the isolated WESL compute kernel passed six per-query comparisons on the user's GTX 650/Vulkan, with sub-micro-unit field-value error and no material/quality mismatches.

Evidence against production migration now:
- the flat CPU interpreter did not outperform the recursive tree on primitive queries;
- the current surfel-to-Pixel adapter discards normals and uses screen-aligned square splats, so it is not an oriented-surfel renderer;
- the GPU prototype only evaluates field queries and does not render surfels;
- measured sampler generation costs are material and need to be weighed against the sampled-grid build/query results from the final local run;
- the sampler's reference-coverage metrics are empirical fixture tests, not a formal Hausdorff or universal surface-completeness guarantee.

Phase 3 exits as a completed architecture prototype and comparison harness, not as a production renderer migration. The production renderer remains the control. PR #12 is ready for review; merging remains a separate action.
