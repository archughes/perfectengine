# Phase 2 local validation

> **Completion update — 2026-12-17**
>
> The Phase 1 benchmark harness and Phase 2 GPU execution foundation were integrated into `main` in squash commit
> [`aef541e`](https://github.com/archughes/perfectengine/commit/aef541ed544afaaa2424245c2670dff584c3fd1a).
> The earlier P2 handback reporting compile failures was against obsolete commit
> `6d2b8dda2a5ba2a58247ea4ab4ef9fb868103ee8`; subsequent fixes superseded that state.
>
> **Latest local validation reported on the integration branch:**
> - `cargo test --bin perfectengine`: 10 passed.
> - `cargo test --bin perfectengine-benchmark`: 20 passed.
> - `cargo run --release --bin perfectengine`: started on NVIDIA GeForce GTX 650 / Vulkan.
> - `cargo run --release --bin perfectengine -- gpu-info`: reported NVIDIA GTX 650, driver 475.14, Vulkan, and adapter limits.
> - The immediately preceding benchmark-target test output contained four dead-code warnings for app-only event/resize/texture-creator paths. The merge adds narrow, documented `allow(dead_code)` attributes to those paths; a post-annotation local rerun is still the direct confirmation that the warning output is clean.
>
> The CPU/GPU image comparison remains diagnostic only. Full visual and semantic equivalence is **not** claimed. The integration also includes the WESL build pipeline and the lock-free two-stage projection path. The exact commands below remain useful for reproducing the original validation procedure.

Run from a clean checkout of `phase/02-gpu-correctness`.

## 1. Compile and CPU-side regression tests

```sh
cargo check --all-targets
cargo test --bin perfectengine
cargo test --bin perfectengine-benchmark
```

The test sets cover CPU reference rendering, transform-to-source-index mapping, depth selection, dispatch rounding, shader bounds-guard ordering, atomic-lock ordering, workgroup and buffer limits, benchmark JSON escaping, median, and nearest-rank p95.

## 2. CPU benchmark smoke

```sh
cargo run --release --bin perfectengine-benchmark -- \
  --renderer cpu --scene synthetic-sphere --samples 10000 \
  --width 800 --height 600 --warmup-frames 2 --measure-frames 5 \
  --output results/phase2/cpu-smoke.json

python -m json.tool results/phase2/cpu-smoke.json
```

Confirm both the summary JSON and sibling `cpu-smoke.frames.csv` exist.

## 3. GPU dispatch smoke

Only run on a machine with a working Vulkan adapter.

```sh
cargo run --release --bin perfectengine-benchmark -- \
  --renderer gpu --scene synthetic-sphere --samples 65 \
  --width 800 --height 600 --warmup-frames 0 --measure-frames 1 \
  --output results/phase2/gpu-65.json

python -m json.tool results/phase2/gpu-65.json
```

Repeat with sample counts `1, 63, 64, 65, 127, 128, 129` to exercise partial and full workgroups. Check the `gpu_adapter` metadata and confirm no WGPU validation errors, panics, hangs, or mapping failures.

## 4. Visual and semantic verification still required

The benchmark worker now retains the GPU readback and writes a byte-level comparison against the CPU reference in `cpu_gpu_comparison` (mean absolute byte error, maximum byte error, and differing-byte count). This is diagnostic only: the existing CPU and GPU pipelines are not yet guaranteed to implement identical projection, depth, lighting, or channel-order semantics. Inspect the metrics and images before defining tolerances; do not label GPU output qualified yet.

## 5. Post-integration qualification status

The implementation has been integrated into `main` by explicit project decision. That integration should not be confused with completion of every original Phase 2 acceptance check.

The latest local report establishes both unit-test suites and successful interactive startup on one Vulkan adapter. The following Phase 2 checks are **not present in the latest handback** and remain useful follow-up validation:
- `cargo check --all-targets` on the merged `main` commit.
- A fresh CPU benchmark smoke on the merged commit, with JSON parsed and sibling CSV verified.
- GPU benchmark smoke at all requested counts: `1, 63, 64, 65, 127, 128, 129`.
- Review of GPU comparison images/metrics sufficient to define a visual and semantic correctness strategy.

The earlier P2 compile-error handback was against obsolete commit `6d2b8dda...`; it is superseded by the later test and runtime logs. The latest four warning-only annotations were added after the user's reported benchmark test run and still merit a local rerun to confirm the warning output is clean.

**Qualification verdict:** the Phase 1/2 engineering foundation is integrated and the reported tests/runtime smoke pass, but complete Phase 2 GPU qualification and CPU/GPU visual equivalence remain open.


### Latest post-merge check

On the Phase 3 checkout, `cargo check --all-targets` completed successfully. It emitted a single unused-import warning in the benchmark binary; the import/type use has since been corrected on the Phase 3 branch and needs a confirming rerun. The latest test reports were 17/17 for `perfectengine` and 20/20 for `perfectengine-benchmark`. These results predate the four new texture-coordinate regression tests.
