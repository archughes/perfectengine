param(
    [ValidateSet("sphere", "rounded-box", "capsule")]
    [string]$Shape = "rounded-box",
    [double]$TargetError = 0.08,
    [double]$ProjectionScale = 18.0,
    [double]$TargetPixels = 2.0
)

$ErrorActionPreference = "Stop"

Write-Host "== Phase 12: Rust test suite =="
cargo test --all-targets
if ($LASTEXITCODE -ne 0) {
    throw "cargo test --all-targets failed with exit code $LASTEXITCODE"
}

Write-Host "== Phase 12: adaptive visibility benchmark =="
cargo run --release --bin phase12-visibility-benchmark -- --shape $Shape --target-error $TargetError --projection-scale $ProjectionScale --target-pixels $TargetPixels
if ($LASTEXITCODE -ne 0) {
    throw "phase12-visibility-benchmark failed with exit code $LASTEXITCODE"
}
