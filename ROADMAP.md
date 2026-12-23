# PerfectEngine Development Roadmap

**Current baseline:** Phases 6–12 are integrated into `main`. Phase 11 visual qualification is complete; Phase 12's adaptive CPU visibility prototype is opt-in and remains separate from the production renderer. Native WGPU oriented surfels remain the no-argument renderer default.  
**Current work:** Phase 13 — Materials and Advanced Lighting on `phase/13-materials-advanced-lighting`.  
**Roadmap scope:** Phases 11–20.

This roadmap is an evidence-gated sequence, not a commitment to implement every proposed subsystem regardless of results. Each major research track has an explicit decision point. In particular, the custom surfel collider is intended to compete fairly with Rapier; it is not presumed to replace Rapier.

## Guiding principles

1. **Preserve the native representation.** Prefer algorithms that use oriented surfel data directly instead of repeatedly converting it into polygon meshes or legacy Pixel records.
2. **Separate representations by purpose.** Rendering surfel density and collision representation are related, but they do not need identical density or organization. Collision data should have its own accuracy, hierarchy, and update rules.
3. **Measure before promoting.** Keep reference implementations and reproducible tests. Compare equivalent workloads, quality, memory, and complete user-visible behavior.
4. **Allow hybrid outcomes.** Analytic primitives, Rapier, and a custom surfel collider can coexist where each is strongest.
5. **Do not optimize away visual or physical correctness.** Culling, LOD, contact reduction, and parallelism must preserve declared error and stability limits.

## Completed foundation

| Phase | Scope | Status |
|---|---|---|
| 0–3 | Initial engine and legacy renderer foundations | Complete |
| 4 | Original Rapier/collider integration track | Intentionally skipped; not a dependency of this roadmap |
| 5 | Original procedural-systems track | Intentionally skipped |
| 6 | Implicit fields and CPU oriented-surfel reference integration | Complete |
| 7 | Renderer quality qualification and reference measurements | Complete |
| 8 | Native WGPU oriented-surfel renderer | Complete |
| 9 | Renderer quality/performance optimization | Complete |
| 10 | Application integration and renderer adoption decision | Complete; native WGPU surfels are the default |
| 11 | Renderer stabilization and visual coverage | Complete; qualification captures user-verified and integrated into `main` |
| 12 | Adaptive surfel density and visibility | Integrated opt-in CPU prototype; fixed-density production path retained; performance advantage not established |

The new collider research below is a separately scoped effort. It does not retroactively restart Phase 4 or make Rapier a required engine dependency.

---

## Renderer development

### Phase 11 — Renderer Stabilization and Visual Coverage

**Status:** Complete and integrated into `main`. The user reports the full 18-fixture / 144-view capture set has been run and all captures visually verified. Reported minimum IoU, CPU recall, and GPU precision are 1.0000; contour p95 is 0.00 px. The provided qualification excerpt did not include the complete all-target test/build/smoke console, so that evidence is not claimed here.

**Goal:** establish where the adopted renderer is reliable, where it has visual limitations, and which defects should drive subsequent work.

**Work:**
- Preserve the user-reported completed historical Phase 8/9 visual review and native/legacy GPU camera, light, resize, minimize/restore, and shutdown checks.
- Extend deterministic qualification with a parent/child procedural scene graph, independently cached transformed geometry, equal-depth ownership, and an explicit alpha contract.
- Capture repeatable CPU/GPU/difference images for the 18-fixture set, including a 4.2:1 scale sweep, near-sampling-limit thin slab, closed cavity, and enclosed narrow channel.
- Keep explicit limitations: single-front-layer transparency only; shared GPU asset/instancing resources, spatial culling, and the full scene/asset pipeline remain future work.
- Fix demonstrated correctness defects before adding major visual features.

**Deliverables:** a visual qualification scene set, reference captures, a defect/limitation log, and a repeatable manual/automated regression procedure.

**Exit gate:** no known release-blocking renderer, camera, lighting, or resize defects in the qualified target matrix. Any accepted visual limitations are documented with reproduction scenes.

### Phase 12 — Adaptive Surfel Density and Visibility

**Status:** Integrated into `main` as an opt-in CPU prototype. The user accepted the visual result for integration. Variable-count source proxies and fail-open coverage limits are included. Native-GPU implementation, temporal qualification, and repeatable end-to-end performance advantage are not established; fixed-density native WGPU remains the production default.

**Goal:** reduce work for surfels that do not materially contribute to the final image while preserving silhouette and surface detail.

**Work:**
- Investigate screen-space projected size and view-dependent surfel density.
- Build hierarchical surfel clusters with conservative bounds and useful surface/error metadata.
- Skip fully hidden or redundant work where visibility can be established safely.
- Preserve detail around silhouettes, sharp features, depth discontinuities, and small high-contrast surfaces.
- Prevent temporal popping during camera movement; evaluate hysteresis or stable transitions where necessary.
- Measure CPU construction/update cost, GPU work, memory, and end-to-end frame time.

**Deliverables:** a view-dependent density/visibility prototype, quality/performance comparisons, and a documented error budget.

**Exit gate:** a repeatable performance improvement on representative scenes without unacceptable image error, missing visible surfaces, or unstable temporal behavior. Keep the fixed-density path available as a reference/fallback.

### Phase 13 — Materials and Advanced Lighting

**Status:** 13A material/light contracts and 13B opt-in isotropic GGX are implemented. The user reports the 13C release qualification run completed on an NVIDIA GTX 650: CPU/native-WGPU opaque coverage IoU was 1.0 in all five views, with small byte-level differences. The user has now confirmed clean `cargo fmt --check`, 103 passing tests, and a successful release qualification rebuild/run with no compiler warnings in the supplied output. Visual capture review and an explicit parity tolerance remain open; legacy lighting remains the default. The qualification harness now emits a single 5×3 CPU/GPU/difference contact sheet to simplify capture review.

**Goal:** develop a richer material and lighting model that takes advantage of oriented surface data.

**Work:**
- Define material parameters and a stable lighting interface.
- Improve diffuse and specular response using surfel normals and tangent orientation.
- Evaluate roughness/metallic behavior, ambient occlusion, soft shadows, and reflections as separate experiments.
- Keep expensive effects optional and profile their costs independently.
- Add reference scenes that isolate each lighting behavior and test overlapping-surface consistency.
- 13C uses a five-sphere roughness sweep, shared-geometry dielectric/metal boundary, thin feature, and opaque/transparent overlap under fixed front, grazing, side, rotated, and back-light views.
- Capture CPU, native WGPU, and difference images; report coverage metrics, byte errors, CPU frame time, GPU wall/stage timings, adapter details, and estimated buffer bytes.
- Emit a half-resolution contact sheet with the five fixed views as rows and CPU/GPU/difference as columns; retain the full-resolution captures for any detailed follow-up.

**Deliverables:** a documented material model, incremental lighting features, reference captures, and performance/quality measurements.

**Exit gate:** material and lighting changes are visually consistent, controllable, covered by reference scenes, and have explicit performance costs. CPU/native-WGPU parity must be measured and visually reviewed before promotion. Do not start anisotropy or optional AO/shadow/reflection experiments until isotropic GGX is qualified. Avoid introducing effects that obscure basic surface or normal errors.

---

## Custom surfel collider versus Rapier

### Phase 14 — Collision Feasibility and Rapier Baselines

**Goal:** determine whether a collider designed around oriented surfels has a meaningful advantage on workloads where surfel geometry is the natural representation.

This is a research and decision phase. Do not begin by assuming the custom collider should replace Rapier.

**Work:**
- Define target workloads: primitive-versus-primitive, primitive-versus-surfel terrain, convex object versus complex surfel surface, surfel-object versus surfel-object, dense static environments, and moving/dynamic environments.
- Establish a reproducible Rapier baseline using a pinned, current-at-test-time version and documented configuration. Record hardware, compiler/build settings, thread count, timestep, and scene/query parameters.
- Compare collision detection independently from complete rigid-body simulation. Measure broad phase and narrow phase separately.
- Define equivalent collision-quality requirements: contact position/normal error, penetration, missed collisions, false positives, contact stability, and continuous-collision expectations.
- Include representative primitive-only cases so a proposed hybrid design can preserve Rapier's strengths.
- Produce a short architecture experiment and cost estimate before committing to a full implementation.

**Deliverables:** benchmark harness and baseline report, workload taxonomy, collision-quality specification, and an explicit feasibility recommendation.

**Exit gate — first GO/NO-GO:** proceed only if there is a credible route to a meaningful advantage in at least one important surfel-heavy workload without sacrificing required collision correctness. Otherwise stop, narrow the use case, or plan a hybrid integration. A custom implementation is not a success merely because it exists.

### Phase 15 — Surfel Collider Representation and Spatial Acceleration

**Goal:** create a collision-specific representation and query structure that uses surfel geometry efficiently.

**Work:**
- Define collision surfels/clusters with positions, normals, local scale, conservative bounds, and any required surface/material metadata.
- Build hierarchical spatial acceleration, such as a BVH or another benchmark-justified structure. Investigate conservative cluster bounds and normal cones to reject irrelevant work.
- Support efficient point, sphere, capsule, oriented-box, and swept-volume queries against static surfel geometry.
- Define dynamic update/refit strategies separately from static geometry construction.
- Keep collider density independent of render density; provide controlled refinement near contact regions.
- Avoid all-pairs surfel testing. Broad-phase rejection and local refinement must be fundamental to the design.

**Deliverables:** collision-data format, hierarchy builder/update path, query API, correctness fixtures, and profiling instrumentation.

**Exit gate:** conservative queries do not miss reference intersections in the deterministic test set, and the hierarchy scales materially better than brute-force surfel scans as geometry grows.

### Phase 16 — Narrow-Phase Collision and Contact Generation

**Goal:** produce accurate, stable contact candidates between common rigid-body shapes and surfel geometry.

**Work:**
- Implement sphere and capsule contacts first, followed by oriented boxes and convex shapes.
- Investigate surfel-cluster versus surfel-cluster and moving surfel-object interactions as separate milestones.
- Generate coherent contact points and normals from local surface neighborhoods.
- Reduce dense raw contacts into compact, stable manifolds without erasing important edge or corner contacts.
- Handle thin surfaces, sharp edges, concavities, holes, overlapping samples, uneven surfel spacing, and double-sided/one-sided surface rules explicitly.
- Define what constitutes a solid volume versus a surface-only collider; do not infer reliable inside/outside behavior from an arbitrary open surfel cloud.

**Deliverables:** narrow-phase query implementations, contact-manifold generation/reduction, adversarial test scenes, and accuracy reports.

**Exit gate:** collision results meet the Phase 14 accuracy specification with no unexplained false negatives, and contact generation remains stable under small transform changes and varied sampling density.

### Phase 17 — Dynamic Physics Integration and Continuous Collision

**Goal:** demonstrate that surfel-generated contacts are usable in moving rigid-body scenes.

**Work:**
- Integrate contact data with a solver interface without coupling the collider to one particular rigid-body solver.
- Test penetration correction, friction, restitution, persistent contacts, sleeping/waking, and collision events.
- Add swept collision/continuous collision detection for fast-moving objects and thin geometry.
- Compare stability and tunneling behavior against Rapier on equivalent scenes.
- First test the custom collider with an established solver where practical. Treat writing/replacing the rigid-body solver as a separate decision, not an automatic requirement.

**Deliverables:** dynamic collision demos, solver adapter/interface, CCD tests, and side-by-side stability reports.

**Exit gate:** repeatable dynamic scenes without unacceptable tunneling, jitter, energy blow-up, or deep persistent penetration. The custom collision system must not require replacing the entire physics stack to demonstrate value.

### Phase 18 — Collider Optimization and Rapier Competition

**Goal:** optimize the custom collider and decide where it should be used in PerfectEngine.

**Work:**
- Profile before optimizing; investigate SIMD, cache/layout improvements, parallel broad/narrow phase, persistent query/contact caches, and GPU assistance only where transfer and synchronization costs justify it.
- Run collision-only and complete-simulation benchmarks separately.
- Compare single-threaded and multithreaded modes, static and dynamic scenes, object counts, geometry sizes, and representative collision types.
- Record p50/p95 timings, throughput, memory, candidate/contact counts, accuracy, false positives/negatives, and stability.
- Repeat tests on the qualified target and at least one materially different hardware class before making broad compatibility claims.

**Proposed decision criteria:**
- Require equivalent collision correctness and stability; speed is not a substitute for missed contacts or visibly worse physical behavior.
- Target at least a 25% p95 improvement in the preselected surfel-heavy workloads at equivalent quality before calling the custom path a meaningful performance winner. Treat this as a proposed engineering gate to be frozen in Phase 14, not as an established result.
- Do not require the custom collider to beat Rapier on primitive-only cases. A hybrid design is a valid win if it selects the best path without material regression.
- Evaluate memory and update costs, not only narrow-phase throughput.

**Deliverables:** final Rapier comparison report and one of three explicit outcomes:
1. **GO — custom collider:** use the custom system for the workloads where it demonstrably wins.
2. **GO — hybrid:** use analytic/Rapier paths for their strong cases and surfel collision for the workloads where it wins.
3. **NO-GO:** retain Rapier and/or analytic collision paths; preserve research findings without forcing an inferior collider into the engine.

A complete custom physics solver is not required for a collider GO. It must earn its own justification.

---

## Scene and scale

### Phase 19 — Full Scene and Asset Pipeline

**Goal:** move from isolated renderer demonstrations to reusable multi-object scenes and a maintainable asset workflow.

**Work:**
- Define a scene model for multiple independently transformed objects, shared geometry, materials, cameras, and lights.
- Separate asset loading/building from per-frame rendering and scene updates.
- Establish import and validation paths for existing MSH geometry and native surfel assets; choose additional formats based on actual use cases.
- Support reusable geometry/material resources without duplicating large buffers unnecessarily.
- Define scene save/load or a clear data-driven scene description.
- Integrate collision assets through a stable interface, allowing render and collision representations to differ where appropriate.
- Add representative multi-object scenes that exercise transforms, instancing/reuse, and mixed geometry types.

**Deliverables:** scene representation, asset import/build pipeline, resource lifetime rules, sample scenes, and reproducible scene loading.

**Exit gate:** users can build, load, and render a multi-object scene with independent transforms, shared assets, materials, cameras, and lights without relying on hard-coded demo branches.

### Phase 20 — Large-Scene Scalability

**Goal:** scale from bounded demos to large environments while keeping memory, latency, and frame time controlled.

**Work:**
- Build world/scene spatial partitioning and hierarchical culling.
- Investigate streaming and asynchronous asset/geometry loading with predictable memory budgets.
- Add region- and object-level LOD that coordinates with Phase 12's surfel-density system.
- Batch GPU work and manage upload/update lifetimes to avoid unnecessary copies and synchronization.
- Coordinate collision-world partitioning and query locality with the Phase 15 collider hierarchy, regardless of whether Phase 18 selects custom, hybrid, or Rapier collision.
- Test large static worlds, moving objects, dense local interactions, and camera traversal across streamed regions.
- Measure startup/load time, steady-state frame p50/p95, memory/residency, streaming stalls, visibility accuracy, and collision-query latency.

**Deliverables:** scalable world partitioning, streaming/resource budgets, LOD/culling policy, and large-scene benchmark suite.

**Exit gate:** a documented large-scene target is met with stable visual quality, bounded memory, no missing visible/collidable regions, and acceptable frame/streaming/query latency. Define target scale and budgets during Phase 20 planning before implementation.

---

## Dependencies and decision boundaries

- Phases 11–13 improve the rendering baseline and should produce scenes useful to collider and scene-pipeline tests.
- Phase 14 must freeze workloads and quality criteria before Phase 15–18 implementation and optimization.
- Phase 15–16 build collision representation and contact generation; Phase 17 validates dynamic behavior; Phase 18 decides adoption.
- Phase 19 can use the winning Phase 18 outcome, including Rapier or a hybrid. It must not assume a custom collider wins.
- Phase 20 builds on the scene/asset pipeline and coordinates with both the adaptive renderer hierarchy (Phase 12) and whichever collision path survives Phase 18.
- Do not restart the original skipped Phase 4 or Phase 5 as prerequisites. The new collision program is independently scoped and may end in NO-GO.

## Parallel track: surfel world

`src/world/` is a self-contained experiment outside the numbered phases. It does not change the default renderer or any phase gate. It does provide working evidence for several of them: GPU cluster LOD and occlusion culling (Phase 12), shadows and transmission (Phase 13), instanced shared assets (Phase 19), and scaling to a million instances (Phase 20). See [WORLD.md](WORLD.md).

## Immediate next step

Qualify the Phase 12 deterministic cluster selector on the target Windows/Vulkan machine. Compare it against the fixed-density Phase 11 renderer on the same fixtures and camera/light views, add continuous camera sweeps for threshold stability, then measure the full cost including CPU selection, GPU input updates, rendering, and presentation. Do not promote the selector or change the default renderer until its image-error and end-to-end performance gates pass.
