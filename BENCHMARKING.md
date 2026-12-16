# Performance benchmark harness

Build with `cargo build --release --bin perfectengine-benchmark`.

Run one configuration with `cargo run --release --bin perfectengine-benchmark -- --renderer cpu --scene synthetic-sphere --samples 100000 --width 1280 --height 720 --warmup-frames 30 --measure-frames 120 --output results/one.json`.

Run a matrix with `python scripts/run_benchmarks.py --binary target/release/perfectengine-benchmark --renderers cpu --output-dir results/run-001`. Generated artifacts under `results/` are local-only and ignored by Git; the single-run and matrix defaults also write there.

Supported synthetic scenes: `synthetic-sphere`, `synthetic-cube`, `high-overlap`, and `large-splat`. GPU output is labelled `gpu_dispatch_corrected_unverified` on the Phase 2 branch; this fixes the known invocation/indexing mismatch but still requires local GPU validation. This first worker reports wall-clock render time only. GPU adapter identity, driver, limits, enabled features, and timestamp-query support are written under `gpu_adapter` (null for CPU). The CPU frame routine is also exposed within the crate as the reference implementation used by correctness fixtures. Frame summaries use an arithmetic mean, midpoint median, nearest-rank p95, and maximum. GPU stage timestamps and detailed stage instrumentation remain outstanding and are never inferred from frame time. GPU runs also include a diagnostic byte-level comparison against the CPU reference; it is not a correctness pass until pipeline semantics and tolerances are validated.
