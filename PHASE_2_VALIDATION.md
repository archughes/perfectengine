# Phase 2 local validation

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

The benchmark worker currently times the GPU render and records adapter diagnostics, but does not read back or compare rendered pixels against the CPU frame. Do not label GPU output qualified yet. A proper GPU-vs-CPU fixture/readback test is still an exit-gate item.

Do not run the full performance matrix until dispatch correctness has passed. Do not merge this branch until local compile/tests and Vulkan smoke are clean.
