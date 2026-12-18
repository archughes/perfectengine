param(
    [ValidateSet("sphere", "rounded-box", "capsule")]
    [string]$Shape = "rounded-box",
    [string]$Fixture = "",
    [string[]]$Fixtures = @(),
    [switch]$AllFixtures,
    [switch]$RenderComparison,
    [switch]$TemporalComparison,
    [double]$TargetError = 0.15,
    [double]$ProjectionScale = 0.0,
    [Alias("TargetPixels")]
    [double]$MaximumProxyCoverageErrorPixels = 2.0,
    [double]$MaximumDepthSpan = 0.005,
    [double]$MinimumNormalCosine = 0.985,
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"

if ($AllFixtures -and (
    -not [string]::IsNullOrWhiteSpace($Fixture) -or $Fixtures.Count -gt 0
)) {
    throw "Use either -AllFixtures, -Fixture, or -Fixtures, not more than one."
}
if (-not [string]::IsNullOrWhiteSpace($Fixture) -and $Fixtures.Count -gt 0) {
    throw "Use either -Fixture or -Fixtures, not both."
}
$Fixtures = @($Fixtures | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })

if ($ProjectionScale -lt 0) {
    throw "ProjectionScale must be positive; omit it or use 0 for the mode-specific default."
}
if ($MaximumDepthSpan -le 0) {
    throw "MaximumDepthSpan must be finite and positive."
}
if ($MinimumNormalCosine -le 0 -or $MinimumNormalCosine -gt 1) {
    throw "MinimumNormalCosine must be greater than 0 and at most 1."
}

if (-not $SkipTests) {
    Write-Host "== Phase 12: Rust test suite =="
    cargo test --all-targets
    if ($LASTEXITCODE -ne 0) {
        throw "cargo test --all-targets failed with exit code $LASTEXITCODE"
    }
}
else {
    Write-Host "== Phase 12: skipping tests (focused diagnostic run) =="
}

Write-Host "== Phase 12: adaptive visibility and orbit benchmark =="
$benchmarkArgs = @(
    "--target-error", "$TargetError",
    "--maximum-proxy-coverage-error-pixels", "$MaximumProxyCoverageErrorPixels",
    "--maximum-depth-span", "$MaximumDepthSpan",
    "--minimum-normal-cosine", "$MinimumNormalCosine"
)

if ($ProjectionScale -gt 0) {
    $benchmarkArgs += @("--projection-scale", "$ProjectionScale")
}

if ($AllFixtures) {
    $benchmarkArgs += "--all-fixtures"
}
elseif ($Fixtures.Count -gt 0) {
    $benchmarkArgs += @("--fixtures", ($Fixtures -join "|"))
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
