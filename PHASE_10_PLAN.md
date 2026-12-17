# Phase 10 — Application Adoption and Renderer Decision

**Status:** Planned  
**Dependency:** Phase 7 qualification, Phase 8 native WGPU path, and Phase 9 performance report  
**Suggested branch:** `phase/10-renderer-adoption`

## Goal

Integrate the native oriented-surfel renderer cleanly into the application and make an explicit, evidence-based decision about whether it should replace the legacy renderer as the default.

This phase is a decision gate, not a commitment to replace the original renderer.

## Work

### 1. Application integration

- Route application scenes through a clear renderer selection boundary.
- Keep legacy Pixel/WESL, CPU oriented-surfel reference, and native WGPU oriented-surfel modes independently selectable.
- Provide a clear fallback when the selected WGPU adapter cannot satisfy required limits or features.
- Preserve the existing legacy launch command and behavior.
- Ensure window resize, camera/light interaction, resource lifetime, and application shutdown are correct for each mode.

### 2. User-facing mode selection

Expose the renderer choice through the existing command-line/configuration style. Do not make the default depend silently on adapter quirks or whether a demo argument happens to be present.

Document what each mode does and avoid calling the legacy Pixel compatibility adapter a native surfel renderer.

### 3. Go/no-go review

Use the Phase 7 image-quality report and Phase 9 performance report.

A default switch is permitted only when all of these are true:

- The Phase 7 correctness and visual-quality gates pass.
- The Phase 9 target-hardware performance gate passes, or a separately documented quality/capability decision explicitly accepts a measured performance tradeoff.
- The target GTX 650 configuration remains supported, or the fallback behavior is explicit and tested.
- The full application smoke suite passes.
- The legacy renderer remains available as a fallback for at least one release/milestone after promotion.

If the evidence does not support promotion, keep the new renderer opt-in. That is a valid Phase 10 result.

### 4. Documentation and release evidence

Publish a concise comparison table containing:

- Supported modes and hardware.
- Image-quality results and known regressions.
- Performance p50/p95 on named hardware.
- Startup and memory costs.
- Known limitations and fallback behavior.
- The explicit default-renderer decision and its rationale.

## Acceptance criteria

- [ ] Legacy CPU Pixel, legacy WGPU Pixel, CPU oriented-surfel, and native WGPU oriented-surfel modes remain independently selectable.
- [ ] Existing legacy launch behavior is preserved.
- [ ] Fallback behavior is deterministic and tested.
- [ ] The full build, test, and interactive smoke suite passes.
- [ ] The default-renderer decision cites Phase 7 and Phase 9 evidence.
- [ ] The legacy renderer is retained as a fallback.
- [ ] Documentation makes no unsupported quality or speed claims.

## Out of scope

- Removing the legacy renderer.
- Replacing the default without satisfying the decision gate.
- Adding unrelated engine features.
- Rapier, collider work, or procedural systems.

## Exit deliverable

A production-integrated, selectable renderer set and a documented go/no-go decision. "Keep the legacy renderer as default" is an acceptable outcome when the evidence does not justify a switch.
