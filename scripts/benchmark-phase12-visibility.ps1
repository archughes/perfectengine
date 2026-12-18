param(
    [ValidateSet("sphere", "rounded-box", "capsule")]
    [string]$Shape = "rounded-box",
    [string]$Fixture = "",
    [switch]$AllFixtures,
    [switch]$RenderComparison,
    [double]$TargetError = 0.08,
    [double]$ProjectionScale = 18.0,
    [double]$TargetPixels = 2.0
)

$ErrorActionPreference = "Stop"

if ($AllFixtures -and -not [string]::IsNullOrWhiteSpace($Fixture)) {
    throw "Use either -AllFixtures or -Fixture, not both."
}

Write-Host "== Phase 12: Rust test suite =="
cargo test --all-targets
if ($LASTEXITCODE -ne 0) {
    throw "cargo test --all-targets failed with exit code $LASTEXITCODE"
}

Write-Host "== Phase 12: adaptive visibility and orbit benchmark =="
$benchmarkArgs = @(
    "--projection-scale", "$ProjectionScale",
    "--target-pixels", "$TargetPixels"
)

if ($AllFixtures) {
    $benchmarkArgs += "--all-fixtures"
}
elseif (-not [string]::IsNullOrWhiteSpace($Fixture)) {
    $benchmarkArgs += @("--fixture", $Fixture)
}
else {
    $benchmarkArgs += @(
        "--shape", $Shape,
        "--target-error", "$TargetError"
    )
}

cargo run --release --bin phase12-visibility-benchmark -- @benchmarkArgs
if ($RenderComparison) {
    $benchmarkArgs += "--render-comparison"
}

if ($RenderComparison) {
    Write-Host "CPU fixed-density vs adaptive image comparison enabled (8 views per fixture)."
}

cargo run --release --bin phase12-visibility-benchmark -- @benchmarkArgs
if ($LASTEXITCODE -ne 0) {
    throw "phase12-visibility-benchmark failed with exit code $LASTEXITCODE"
}
