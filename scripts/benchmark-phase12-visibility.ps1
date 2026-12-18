param(
    [ValidateSet("sphere", "rounded-box", "capsule")]
    [string]$Shape = "rounded-box",
    [string]$Fixture = "",
    [switch]$AllFixtures,
    [switch]$RenderComparison,
    [switch]$TemporalComparison,
    [double]$TargetError = 0.15,
    [double]$ProjectionScale = 0.0,
    [double]$TargetPixels = 2.0
)

$ErrorActionPreference = "Stop"

if ($AllFixtures -and -not [string]::IsNullOrWhiteSpace($Fixture)) {
    throw "Use either -AllFixtures or -Fixture, not both."
}
if ($ProjectionScale -lt 0) {
    throw "ProjectionScale must be positive; omit it or use 0 for the mode-specific default."
}

Write-Host "== Phase 12: Rust test suite =="
cargo test --all-targets
if ($LASTEXITCODE -ne 0) {
    throw "cargo test --all-targets failed with exit code $LASTEXITCODE"
}

Write-Host "== Phase 12: adaptive visibility and orbit benchmark =="
$benchmarkArgs = @(
    "--target-error", "$TargetError",
    "--target-pixels", "$TargetPixels"
)

if ($ProjectionScale -gt 0) {
    $benchmarkArgs += @("--projection-scale", "$ProjectionScale")
}

if ($AllFixtures) {
    $benchmarkArgs += "--all-fixtures"
}
elseif (-not [string]::IsNullOrWhiteSpace($Fixture)) {
    $benchmarkArgs += @("--fixture", $Fixture)
}
else {
    $benchmarkArgs += @("--shape", $Shape)
}

if ($RenderComparison) {
    $benchmarkArgs += "--render-comparison"
    Write-Host "CPU fixed-density vs adaptive image comparison enabled (8 views per fixture)."
}
if ($TemporalComparison) {
    $benchmarkArgs += "--temporal-comparison"
    Write-Host "32-step CPU image-space temporal comparison enabled."
    if ($AllFixtures) {
        Write-Warning "Temporal comparison across every fixture is very expensive; use -Fixture for focused runs first."
    }
}

cargo run --release --bin phase12-visibility-benchmark -- @benchmarkArgs
if ($LASTEXITCODE -ne 0) {
    throw "phase12-visibility-benchmark failed with exit code $LASTEXITCODE"
}
