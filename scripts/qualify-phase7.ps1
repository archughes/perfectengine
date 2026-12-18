[CmdletBinding()]
param(
    [string]$OutputRoot = "results/phase7",
    [switch]$SkipGpuMatrix
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

function Invoke-Checked {
    param([string]$Program, [string[]]$Arguments)
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

$commitSha = (& git rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($commitSha)) {
    throw "Could not determine the current commit SHA."
}

$outputPath = Join-Path $repoRoot $OutputRoot
$qualityPath = Join-Path $outputPath "quality"
$performancePath = Join-Path $outputPath "performance"
New-Item -ItemType Directory -Force -Path $qualityPath | Out-Null
New-Item -ItemType Directory -Force -Path $performancePath | Out-Null

Write-Host "Phase 7 qualification commit: $commitSha"
Invoke-Checked "cargo" @("test", "--all-targets")
Invoke-Checked "cargo" @("build", "--release", "--bin", "geometry-benchmark", "--bin", "perfectengine-benchmark")

$geometryBenchmark = Join-Path $repoRoot "target/release/geometry-benchmark.exe"
$benchmarkWorker = Join-Path $repoRoot "target/release/perfectengine-benchmark.exe"
if (-not (Test-Path $geometryBenchmark)) { throw "Missing benchmark binary: $geometryBenchmark" }
if (-not (Test-Path $benchmarkWorker)) { throw "Missing benchmark binary: $benchmarkWorker" }

$shapes = @("sphere", "rounded-box", "capsule", "composite")
foreach ($shape in $shapes) {
    $imagePath = Join-Path $qualityPath $shape
    New-Item -ItemType Directory -Force -Path $imagePath | Out-Null
    $jsonPath = Join-Path $qualityPath "$shape.json"
    $arguments = @(
        "--shape", $shape,
        "--commit-sha", $commitSha,
        "--build-profile", "release",
        "--target-error", "0.15",
        "--bounds-extent", "1.5",
        "--warmup-runs", "2",
        "--measure-runs", "10",
        "--reference-samples", "2048",
        "--field-query-comparison",
        "--field-query-count", "65536",
        "--field-query-warmup-runs", "2",
        "--field-query-measure-runs", "10",
        "--render-comparison",
        "--render-width", "512",
        "--render-height", "512",
        "--render-pixels-per-world-unit", "64",
        "--render-reference-samples", "65536",
        "--render-warmup-frames", "5",
        "--render-measure-frames", "60",
        "--render-footprint-scales", "0.65",
        "--render-output", $imagePath,
        "--output", $jsonPath
    )
    Write-Host "Qualifying $shape..."
    Invoke-Checked $geometryBenchmark $arguments
}

$teapotOutput = Join-Path $qualityPath "teapot"
$teapotJson = Join-Path $qualityPath "teapot-parity.json"
New-Item -ItemType Directory -Force -Path $teapotOutput | Out-Null
$teapotArguments = @(
    "--teapot-parity",
    "--commit-sha", $commitSha,
    "--build-profile", "release",
    "--teapot-parity-output", $teapotOutput,
    "--teapot-parity-json", $teapotJson,
    "--teapot-parity-warmup-frames", "5",
    "--teapot-parity-measure-frames", "60"
)
Write-Host "Measuring teapot numerical parity..."
Invoke-Checked $geometryBenchmark $teapotArguments

$matrixExitCode = 0
if (-not $SkipGpuMatrix) {
    Write-Host "Running legacy CPU/WGPU benchmark matrix..."
    $matrixArguments = @(
        "scripts/run_benchmarks.py",
        "--binary", $benchmarkWorker,
        "--renderers", "cpu,gpu",
        "--build-profile", "release",
        "--resolutions", "800x600,1280x720",
        "--sample-counts", "10000,100000,350000",
        "--scenes", "synthetic-sphere,high-overlap",
        "--warmup-frames", "30",
        "--measure-frames", "120",
        "--output-dir", $performancePath
    )
    & "python" @matrixArguments
    $matrixExitCode = $LASTEXITCODE
}

$reportPath = Join-Path $outputPath "REPORT.md"
$summaryArguments = @(
    "scripts/summarize_phase7.py",
    "--quality-dir", $qualityPath,
    "--performance-summary", (Join-Path $performancePath "summary.json"),
    "--output", $reportPath
)
Invoke-Checked "python" $summaryArguments

Write-Host "Phase 7 report: $reportPath"
Write-Host "Raw results remain under: $outputPath"
if ($matrixExitCode -ne 0) {
    throw "One or more legacy CPU/WGPU matrix configurations failed (exit $matrixExitCode). The report and per-configuration error.json files were still written; review them before accepting the matrix."
}
