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

The script runs cargo test --all-targets, builds the two benchmark binaries in release mode, and executes fixed sphere, rounded-box, capsule, and composite-union fixtures. Each fixture uses a 65,536-point implicit-field render reference, a separate 2,048-point directed-coverage diagnostic, four fixed object orientations (front/three-quarter/grazing/rotated), and two fixed light positions (key and side), yielding eight view/light captures per shape. It writes PNG captures and JSON results to the ignored results/phase7 directory.

The quality output reports:

- Directed surface-to-sample distance and normal angular error against independent closed-form primitive gradients; the composite uses the active primitive identified by material attribution.
- Silhouette IoU, reference recall, candidate precision, false-hole fraction, and symmetric contour distance.
- Mean shading-byte error over pixels covered by both the dense reference and candidate.
- Same-geometry CPU Pixel and CPU oriented-surfel frame timing (mean/median/p95/max); surfel preparation cost is reported separately.
- Dense reference, candidate surfel, legacy Pixel, and difference PNG captures.

The dense image reference is a high-density sample of the analytic implicit field. Both the dense reference and the candidate use the production CPU oriented-surfel rasterizer, so the image metrics isolate sampler coverage and normals; they are not an independent proof of rasterizer superiority. CPU Pixel timing uses the calibrated legacy adapter built from the same candidate samples.

The script then runs the legacy CPU/WGPU Pixel matrix at 10k, 100k, and 350k samples for two scene stress profiles and two resolutions. Use -SkipGpuMatrix only when isolating CPU image qualification; that does not satisfy the legacy WGPU baseline requirement.

A consolidated REPORT.md is generated from the JSON files. Raw images, per-frame CSV data, environment metadata, and benchmark summaries remain local and are ignored by Git. Each quality JSON records the current commit SHA; the matrix environment file records commit, branch, OS, architecture, adapter, and benchmark settings.


The full runner also produces a numerical teapot parity capture from the actual repository assets. It loads the same MSH nodes and texture data used by the application, compares the legacy CPU Pixel renderer with the CPU oriented-surfel renderer using legacy distance-only lighting, and reproduces the application's default 800x600 camera and light. The JSON records point counts, mask IoU, mean/max byte error, changed-byte count, symmetric contour distance, preparation time, CPU frame timings, and paths to the two renders and difference image. This is a compatibility measurement only; it is not an analytic quality reference or evidence that either renderer is better.

## Reading results

- IoU closer to 1, lower false-hole fraction, lower contour distance, lower normal angular error, and lower shading-byte error indicate closer agreement with the dense field-derived reference.
- A legacy/surfel mean-frame-time ratio above 1 indicates the CPU surfel path was faster for that measured workload. Check p95 as well; do not infer a general win from one scene or view.
- The benchmark does not automatically declare thresholds or a winner. Freeze tolerances only after reviewing repeatability and target-hardware noise.
- The existing WGPU benchmark is a legacy Pixel baseline. It is not a native WGPU oriented-surfel comparison.

Generated artifacts under results/ are local-only and intentionally not committed.


## Phase 8 native WGPU surfel qualification

Run:

```powershell
.\scripts\qualify-phase8.ps1
```

The runner builds/tests the application and benchmark, then uses the same sampled surfel records in the CPU oriented-surfel renderer and native WGPU compute renderer across sphere, rounded-box, capsule, and composite fixtures. It records image-mask, contour, byte/shading, and timing metrics for four orientations and two light positions per fixture, along with adapter/driver metadata. It also checks empty input, a 350,000-surfel multi-batch workload, repeated-frame determinism, and resize.

The GPU frame wall time includes submission and blocking readback, not just device execution. It is not directly comparable to a presentation-inclusive application frame time. The runner writes `results/phase8/REPORT.md` and local JSON/PNG artifacts; no automatic renderer winner or performance claim is produced.

## Phase 9 native WGPU optimization profile

Run the release-mode target qualification from Windows PowerShell:

```powershell
.\scripts\qualify-phase9.ps1
```

The runner first executes all-target tests and builds the app, geometry benchmark, and hidden-window benchmark worker. It then profiles CPU oriented-surfel vs native WGPU parity across the four analytic fixtures and three image sizes; adds 8x duplicated-sample overlap cases; profiles the repository MSH teapot; performs a 350k-surfel per-batch vs grouped-compute-pass A/B; and runs two same-input hidden-window matrices for CPU Pixel, legacy WGPU Pixel, and native WGPU surfels. The 1920x1080 analytic and hidden-window GPU probes are enabled by default and can be omitted with `-Skip1080p` when isolating a supported-resolution issue.

The native off-screen renderer records per-stage hardware GPU timestamps when `TIMESTAMP_QUERY` is supported. These are separate from host wall times. The hidden-window worker writes total render-call times, renderer work time, SDL texture upload/presentation-call time, startup, geometry generation, and renderer load separately. Its per-frame CSV is kept beside each JSON result.

The predeclared gate requires at least two paired runs for all 12 core configurations and at least 10% lower p95 total render-call time than legacy WGPU Pixel on the high-overlap 350k 1280x720 workload. Any other core paired configuration regressing by more than 5% fails the regression gate. An incomplete matrix is reported as inconclusive, not passed. The benchmark reports estimated buffer footprint, static-geometry upload bytes, and per-frame input upload bytes from source layouts and the current command stream, not driver resident-memory telemetry.

The runner writes `results/phase9/REPORT.md`, per-run JSON, CSV, PNG captures, capacity A/B output, adapter details, and environment metadata. Generated `results/` content remains local-only. No timing win or renderer promotion is asserted until the target results meet the gates and image output is reviewed.
