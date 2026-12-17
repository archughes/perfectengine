# Performance benchmark harness

## Existing CPU and WGPU Pixel benchmark

Build with:

    cargo build --release --bin perfectengine-benchmark

Run one configuration:

    cargo run --release --bin perfectengine-benchmark -- --renderer cpu --scene synthetic-sphere --samples 100000 --width 1280 --height 720 --warmup-frames 30 --measure-frames 120 --output results/one.json

Run a matrix:

    python scripts/run_benchmarks.py --binary target/release/perfectengine-benchmark.exe --renderers cpu,gpu --output-dir results/phase7/performance

Supported synthetic scenes: synthetic-sphere, synthetic-cube, high-overlap, and large-splat. Frame summaries use mean, median, nearest-rank p95, and maximum. GPU metadata includes adapter identity, driver, limits, enabled features, and timestamp-query support.

The GPU worker measures wall-clock render-call time. It does not report GPU execution time, and its diagnostic CPU/GPU byte comparison is not a correctness pass until pipeline semantics and tolerances are separately validated. Never present queue/dispatch wall time as device execution time.

## Phase 7 renderer qualification

Run the complete local qualification on the target Windows machine:

    .\scripts\qualify-phase7.ps1

The script runs cargo test --all-targets, builds the two benchmark binaries in release mode, and executes fixed sphere, rounded-box, capsule, and composite-union fixtures. Each geometry fixture uses a deterministic 65,536-point implicit-field reference, fixed front/three-quarter/grazing/rotated views, normal-based lighting, and a fixed warm-up/measurement window. It writes PNG captures and JSON results to the ignored results/phase7 directory.

The quality output reports:

- Directed surface-to-sample distance and normal angular error against finite-difference field gradients.
- Silhouette IoU, reference recall, candidate precision, false-hole fraction, and symmetric contour distance.
- Mean shading-byte error over pixels covered by both the dense reference and candidate.
- Same-geometry CPU Pixel and CPU oriented-surfel frame timing (mean/median/p95/max); surfel preparation cost is reported separately.
- Dense reference, candidate surfel, legacy Pixel, and difference PNG captures.

The dense image reference is a high-density sample of the analytic implicit field. Both the dense reference and the candidate use the production CPU oriented-surfel rasterizer, so the image metrics isolate sampler coverage and normals; they are not an independent proof of rasterizer superiority. CPU Pixel timing uses the calibrated legacy adapter built from the same candidate samples.

The script then runs the legacy CPU/WGPU Pixel matrix at 10k, 100k, and 350k samples for two scene stress profiles and two resolutions. Use -SkipGpuMatrix only when isolating CPU image qualification; that does not satisfy the legacy WGPU baseline requirement.

A consolidated REPORT.md is generated from the JSON files. Raw images, per-frame CSV data, environment metadata, and benchmark summaries remain local and are ignored by Git. Each quality JSON records the current commit SHA; the matrix environment file records commit, branch, OS, architecture, adapter, and benchmark settings.

## Reading results

- IoU closer to 1, lower false-hole fraction, lower contour distance, lower normal angular error, and lower shading-byte error indicate closer agreement with the dense field-derived reference.
- A legacy/surfel mean-frame-time ratio above 1 indicates the CPU surfel path was faster for that measured workload. Check p95 as well; do not infer a general win from one scene or view.
- The benchmark does not automatically declare thresholds or a winner. Freeze tolerances only after reviewing repeatability and target-hardware noise.
- The existing WGPU benchmark is a legacy Pixel baseline. It is not a native WGPU oriented-surfel comparison.

Generated artifacts under results/ are local-only and intentionally not committed.
