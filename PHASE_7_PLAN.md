# Phase 7 — Renderer Qualification and Evidence

**Status:** Planned  
**Dependency:** Phase 6 integration checkpoint  
**Suggested branch:** `phase/07-renderer-qualification`

## Goal

Create a repeatable test and benchmark suite that can answer four separate questions:

1. Is the oriented-surfel renderer geometrically correct?
2. Does it provide a demonstrable capability that the legacy Pixel renderer lacks?
3. Does it improve image quality in predeclared cases?
4. What does it cost in CPU time, GPU time, memory, startup, and data transfer?

Phase 7 is an evidence phase. Do not implement the native WGPU surfel renderer here, and do not tune results to make one renderer win.

## Work

### 1. Establish fixed comparison scenes

Create deterministic fixtures with stored scene parameters and repeatable camera/light settings:

- Analytic sphere, rounded box, and capsule.
- Composite CSG union and subtraction, including the existing cutout.
- A curved surface and a flat/near-flat region that expose normal and footprint behavior.
- The original teapot MSH fixture for legacy appearance parity.

For representation comparisons, feed the same sampled positions, colors, radii, and sample ordering to the CPU oriented-surfel path and the legacy Pixel adapter wherever possible. Record cases where the representations necessarily differ.

### 2. Establish independent references

Do not use one renderer as the unquestioned ground truth for another.

- Use analytic implicit-field evaluation / high-resolution reference images for silhouette and surface-coverage tests on known primitives.
- Compare generated surfel normals with analytic field gradients where available.
- Use an explicitly defined diffuse-light reference for normal-lighting tests.
- Retain the teapot only as a compatibility/parity fixture. It is not an analytic quality reference.

### 3. Add deterministic image-quality measurements

Generate off-screen RGBA outputs and machine-readable result summaries for fixed camera/light configurations. At minimum, measure:

- Silhouette intersection-over-union.
- Symmetric contour distance in pixels.
- Surface coverage / false-hole rate inside the expected silhouette.
- Normal angular error against the analytic reference.
- Shading error against the defined normal-lighting reference.
- Image difference for the teapot parity fixture.

Include front, three-quarter, grazing-angle, and rotated views. Include light positions that cause meaningful directional changes across surfaces.

Store raw captures and JSON summaries under ignored local result directories. Record commit SHA, build profile, resolution, camera, light, sample count, and renderer/backend with every run.

### 4. Establish fair performance baselines

Measure these separately:

- Legacy CPU Pixel renderer.
- CPU oriented-surfel reference renderer.
- Legacy WGPU Pixel renderer / compatibility path.
- Geometry sampling and scene startup, independently of steady-state rendering.

Use release builds, warm-up frames, and a fixed measured-frame count. Report mean, median, p95, maximum frame time, frames/second, sample count, and memory/upload size where available. Record GPU adapter, driver, backend, and feature support.

The existing benchmark harness reports wall-clock frame timing and documents GPU timing limitations. Extend it only where needed to exercise the actual oriented-surfel data path. Do not label queue/dispatch wall time as GPU execution time. Use GPU timestamp queries only when supported and clearly mark unavailable stages.

### 5. Freeze acceptance thresholds

Before Phase 8 starts, publish the baseline results and lock the pass/fail thresholds for:

- Numerical and geometric correctness.
- Teapot parity tolerance.
- The specific camera/light cases in which oriented surfels must demonstrate a quality or capability advantage.
- Acceptable performance and memory budgets on the target GTX 650 environment.

Choose thresholds from measured baseline noise and reference accuracy, not after seeing Phase 8 results. Keep raw results so the comparison can be independently repeated.

## Acceptance criteria

- [ ] Fixed scenes and camera/light cases are deterministic.
- [ ] Off-screen image capture and JSON result output are reproducible.
- [ ] Silhouette, contour, coverage, normal, and shading metrics are tested.
- [ ] Teapot parity has an explicit numerical tolerance.
- [ ] CPU and legacy WGPU baselines are measured separately.
- [ ] Sampling/startup time is reported separately from frame time.
- [ ] Hardware/driver/build metadata accompanies performance results.
- [ ] Pass/fail thresholds are written down and frozen before Phase 8.
- [ ] No claim of performance improvement is made unless the measured results support it.

## Out of scope

- Native WGPU surfel rendering.
- General renderer optimization.
- Replacing the default renderer.
- Rapier, collider work, procedural systems, ray tracing, or reflections.

## Exit deliverable

A checked-in qualification plan and test harness, plus local baseline result artifacts and a concise report stating exactly where oriented surfels match, improve, regress, or remain unproven.
