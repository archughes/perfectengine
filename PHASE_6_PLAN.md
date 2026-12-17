# Phase 6 — Renderer Integration and Optimization

## Scope

Phase 6 integrates the Phase 3 implicit-field and adaptive-surfel architecture into the interactive application. Phases 4 (Rapier/collider integration) and 5 (procedural systems) remain intentionally skipped.

The Phase 6 deliverable is an opt-in CPU oriented-surfel reference path, a legacy Pixel compatibility comparison, and a teapot appearance-parity fixture. It does **not** establish that the new renderer is generally higher quality or faster than the original renderer.

## Current integration checkpoint

- The application has an opt-in `surfel-demo` mode that builds a composite scene from sphere, rounded-box, capsule, union, and difference fields.
- The scene is adaptively sampled once at startup with bounded cell and surfel budgets.
- `SurfelRenderer` is a direct CPU reference renderer. It projects each surfel tangent frame into a screen-space ellipse, uses depth testing, preserves material color, and applies diffuse lighting from the surfel normal.
- The same sampled geometry can be sent through the existing WGPU Pixel renderer using the Phase 3 compatibility adapter. That adapter deliberately drops normals and retains the old square-splat behavior.
- The default application and its legacy Pixel/Gmsh scene remain unchanged.
- A teapot comparison mode loads the original `mesh_output.msh` node set for both legacy Pixel view (`teapot`) and direct oriented-surfel view (`teapot-surfel`); the surfel path derives normals from MSH surface elements.
- Teapot samples use a footprint calibrated to approximate the original 2x2 Pixel coverage at the default camera. Teapot comparison lighting uses the original distance-only attenuation; the implicit-field demo retains normal-based diffuse lighting.
- The user has visually confirmed that the latest teapot comparison appearances match. This is a parity observation, not proof of a general quality or performance improvement.
- No claim is made that the current WGPU path is an oriented-surfel renderer.

## Validation status

The application integration is committed on the Phase 6 branch. The user has visually checked teapot appearance parity on the latest branch head. A fresh full validation batch after the latest commit and a measured performance comparison remain to be confirmed locally.

Run the consolidated batch from the repository root:

    .\\scripts\\validate-phase6.ps1

Then launch:

    cargo run --release -- surfel-demo
    cargo run --release -- gpu surfel-demo gpu-info framerate
    cargo run --release -- cpu teapot framerate
    cargo run --release -- teapot-surfel framerate
    cargo run --release -- gpu

Check that the direct CPU surfel path displays all material groups and the cutout, camera/light controls work, resize is correct, the compatibility path remains operational, and the legacy default application still loads.

## Phase 6 completion gate

- [ ] `cargo check --all-targets` passes.
- [ ] All test binaries pass.
- [ ] Release build succeeds.
- [ ] CPU surfel demo and WGPU compatibility demo launch and remain interactive.
- [ ] Teapot appearance parity remains confirmed at the documented comparison settings.
- [ ] Legacy default application remains unchanged and usable.

## Follow-on phases

The remaining renderer qualification and adoption work is split into separate evidence-gated phases:

1. **Phase 7 — Renderer Qualification and Evidence:** establish reproducible image-quality, capability, and performance baselines.
2. **Phase 8 — Native WGPU Oriented-Surfel Renderer:** implement a true GPU surfel path without converting samples to legacy Pixels.
3. **Phase 9 — Quality and Performance Optimization:** profile the native GPU path and optimize measured bottlenecks against frozen Phase 7 baselines.
4. **Phase 10 — Application Adoption and Renderer Decision:** integrate the qualified path as an explicit application option and make a measured go/no-go decision about changing defaults.

See `PHASE_7_PLAN.md` through `PHASE_10_PLAN.md`.

## Constraints

- Do not add Rapier or collider work.
- Do not open a procedural-systems phase.
- Do not remove the legacy renderer before the new path is qualified.
- Keep visual correctness, new capabilities, and performance measurements as separate claims.
- Do not make the oriented-surfel path the default merely because the teapot comparison looks equivalent.
