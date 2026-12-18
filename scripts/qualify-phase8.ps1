[CmdletBinding()]
param(
    [string]$OutputRoot = "results/phase8"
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
New-Item -ItemType Directory -Force -Path $qualityPath | Out-Null

Write-Host "Phase 8 native WGPU surfel qualification commit: $commitSha"
Invoke-Checked "cargo" @("test", "--all-targets")
Invoke-Checked "cargo" @("build", "--release", "--bin", "perfectengine", "--bin", "geometry-benchmark")

$benchmark = Join-Path $repoRoot "target/release/geometry-benchmark.exe"
if (-not (Test-Path $benchmark)) {
    throw "Missing benchmark binary: $benchmark"
}

$failures = [System.Collections.Generic.List[string]]::new()
foreach ($shape in @("sphere", "rounded-box", "capsule", "composite")) {
    $cpuJson = Join-Path $qualityPath "$shape.json"
    $gpuJson = Join-Path $qualityPath "$shape-gpu.json"
    $images = Join-Path $qualityPath "$shape-gpu.images"
    New-Item -ItemType Directory -Force -Path $images | Out-Null

    $arguments = @(
        "--shape", $shape,
        "--commit-sha", $commitSha,
        "--build-profile", "release",
        "--target-error", "0.15",
        "--bounds-extent", "1.5",
        "--warmup-runs", "2",
        "--measure-runs", "10",
        "--reference-samples", "2048",
        "--gpu-surfel-comparison",
        "--gpu-surfel-output", $gpuJson,
        "--gpu-surfel-warmup-frames", "2",
        "--gpu-surfel-measure-frames", "10",
        "--render-width", "512",
        "--render-height", "512",
        "--render-pixels-per-world-unit", "64",
        "--output", $cpuJson
    )

    Write-Host "Comparing native WGPU and CPU oriented-surfels: $shape"
    & $benchmark @arguments
    if ($LASTEXITCODE -ne 0) {
        $failures.Add("$shape comparison exited with code $LASTEXITCODE")
    }
}

$smokeJson = Join-Path $qualityPath "capacity-smoke.json"
Write-Host "Running empty-scene, 350k-surfel, repeat-frame, and resize smoke checks"
& $benchmark --gpu-surfel-capacity-smoke --commit-sha $commitSha --build-profile release --gpu-surfel-smoke-output $smokeJson
if ($LASTEXITCODE -ne 0) {
    $failures.Add("capacity smoke exited with code $LASTEXITCODE")
}

$reportPath = Join-Path $outputPath "REPORT.md"
$summaryArguments = @(
    "scripts/summarize_phase8.py",
    "--quality-dir", $qualityPath,
    "--output", $reportPath,
    "--commit", $commitSha
)
Invoke-Checked "python" $summaryArguments

Write-Host "Phase 8 report: $reportPath"
Write-Host "Raw captures and JSON: $qualityPath"
if ($failures.Count -gt 0) {
    throw ("Phase 8 GPU checks failed: " + ($failures -join "; ") + ". Review REPORT.md and the matching error output.")
}
