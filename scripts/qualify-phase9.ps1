[CmdletBinding()]
param(
    [string]$OutputRoot = "results/phase9",
    [int]$WarmupFrames = 30,
    [int]$MeasureFrames = 120,
    [int]$RepeatRuns = 2,
    [switch]$SkipWindowMatrix,
    [switch]$Skip1080p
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

if ($WarmupFrames -lt 0 -or $MeasureFrames -lt 2 -or $RepeatRuns -lt 2) {
    throw "Use non-negative warmups, at least two measured frames, and at least two repeat runs."
}

$commitOutput = & git rev-parse HEAD
if ($LASTEXITCODE -ne 0) {
    throw "Could not determine the current commit SHA (git rev-parse failed)."
}
$commitSha = [string]($commitOutput | Select-Object -First 1)
if ([string]::IsNullOrWhiteSpace($commitSha)) {
    throw "Could not determine the current commit SHA (git returned no output)."
}
$commitSha = $commitSha.Trim()

$branchOutput = & git branch --show-current
if ($LASTEXITCODE -ne 0) {
    throw "Could not determine the current Git branch."
}
$branchName = [string]($branchOutput | Select-Object -First 1)
if ([string]::IsNullOrWhiteSpace($branchName)) {
    $branchName = "unknown"
} else {
    $branchName = $branchName.Trim()
}

# RuntimeInformation is unavailable or incomplete on some Windows PowerShell
# / .NET Framework installations; use safe fallbacks instead of chaining a
# method call directly onto a nullable static property.
$osDescription = [string][System.Environment]::OSVersion.VersionString
$architecture = if ([Environment]::Is64BitOperatingSystem) { "64-bit" } else { "32-bit" }
try {
    $runtimeArchitecture = [string][System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    if (-not [string]::IsNullOrWhiteSpace($runtimeArchitecture)) {
        $architecture = $runtimeArchitecture
    }
} catch {
    # Keep the Environment-based fallback.
}

$outputPath = Join-Path $repoRoot $OutputRoot
$qualityPath = Join-Path $outputPath "quality"
$matrixPath = Join-Path $outputPath "window-matrix"
New-Item -ItemType Directory -Force -Path $qualityPath | Out-Null
New-Item -ItemType Directory -Force -Path $matrixPath | Out-Null

$environment = [ordered]@{
    commit_sha = $commitSha
    branch = $branchName
    build_profile = "release"
    os = $osDescription
    architecture = $architecture
    processor_count = [Environment]::ProcessorCount
    warmup_frames = $WarmupFrames
    measured_frames = $MeasureFrames
    repeated_matrix_runs = $RepeatRuns
    renderers = @("cpu", "gpu", "gpu-surfel")
    workloads = @("synthetic-sphere", "high-overlap", "analytic implicit fixtures", "teapot")
    resolutions = @("640x480", "1280x720", "1920x1080 where supported")
}
$environment | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 (Join-Path $outputPath "environment.json")

$failures = [System.Collections.Generic.List[string]]::new()
if ($SkipWindowMatrix) {
    $failures.Add("same-input window matrix was explicitly skipped; Phase 9 performance gates cannot pass")
}
$geometryBenchmark = Join-Path $repoRoot "target/release/geometry-benchmark.exe"
$benchmarkWorker = Join-Path $repoRoot "target/release/perfectengine-benchmark.exe"

Write-Host "Phase 9 renderer optimization qualification commit: $commitSha"
Invoke-Checked "cargo" @("test", "--all-targets")
Invoke-Checked "cargo" @("build", "--release", "--bin", "perfectengine", "--bin", "geometry-benchmark", "--bin", "perfectengine-benchmark")

if (-not (Test-Path $geometryBenchmark)) { throw "Missing geometry benchmark: $geometryBenchmark" }
if (-not (Test-Path $benchmarkWorker)) { throw "Missing hidden-window benchmark: $benchmarkWorker" }

# Native WGPU stage profiles and CPU oriented-surfel parity at three resolutions.
# The GPU values are device timestamp-query measurements when the adapter supports them.
$fixtures = @("sphere", "rounded-box", "capsule", "composite")
$resolutions = @(
    @{ Width = 640; Height = 480 },
    @{ Width = 1280; Height = 720 }
)
if (-not $Skip1080p) {
    $resolutions += @{ Width = 1920; Height = 1080 }
}
foreach ($shape in $fixtures) {
    foreach ($resolution in $resolutions) {
        $tag = "$shape-$($resolution.Width)x$($resolution.Height)"
        $jsonPath = Join-Path $qualityPath "native-$tag.json"
        $imagesPath = Join-Path $qualityPath "native-$tag-images"
        New-Item -ItemType Directory -Force -Path $imagesPath | Out-Null
        $arguments = @(
            "--shape", $shape,
            "--commit-sha", $commitSha,
            "--build-profile", "release",
            "--target-error", "0.15",
            "--bounds-extent", "1.5",
            "--warmup-runs", "1",
            "--measure-runs", "1",
            "--reference-samples", "2048",
            "--gpu-surfel-comparison",
            "--gpu-surfel-output", $jsonPath,
            "--gpu-surfel-warmup-frames", "$WarmupFrames",
            "--gpu-surfel-measure-frames", "$MeasureFrames",
            "--gpu-surfel-repeat-factor", "1",
            "--render-width", "$($resolution.Width)",
            "--render-height", "$($resolution.Height)",
            "--render-pixels-per-world-unit", "64",
            "--output", (Join-Path $qualityPath "sampler-$tag.json")
        )
        Write-Host "Profiling native WGPU fixture $tag..."
        & $geometryBenchmark @arguments
        if ($LASTEXITCODE -ne 0) {
            $failures.Add("native fixture $tag exited with code $LASTEXITCODE")
        }
    }
}

# Controlled high-overlap cases: duplicate identical samples to increase atomic contention.
foreach ($resolution in @(
    @{ Width = 640; Height = 480 },
    @{ Width = 1280; Height = 720 }
)) {
    $tag = "composite-high-overlap-8x-$($resolution.Width)x$($resolution.Height)"
    $jsonPath = Join-Path $qualityPath "native-$tag.json"
    $arguments = @(
        "--shape", "composite",
        "--commit-sha", $commitSha,
        "--build-profile", "release",
        "--target-error", "0.15",
        "--bounds-extent", "1.5",
        "--warmup-runs", "1",
        "--measure-runs", "1",
        "--reference-samples", "2048",
        "--gpu-surfel-comparison",
        "--gpu-surfel-output", $jsonPath,
        "--gpu-surfel-warmup-frames", "$WarmupFrames",
        "--gpu-surfel-measure-frames", "$MeasureFrames",
        "--gpu-surfel-repeat-factor", "8",
        "--render-width", "$($resolution.Width)",
        "--render-height", "$($resolution.Height)",
        "--render-pixels-per-world-unit", "64",
        "--output", (Join-Path $qualityPath "sampler-$tag.json")
    )
    Write-Host "Profiling high-overlap workload $tag..."
    & $geometryBenchmark @arguments
    if ($LASTEXITCODE -ne 0) {
        $failures.Add("high-overlap workload $tag exited with code $LASTEXITCODE")
    }
}

# Real MSH teapot geometry. This is a CPU-reference vs native-GPU comparison;
# the separate hidden-window matrix below compares native against legacy WGPU Pixel.
$teapotJson = Join-Path $qualityPath "teapot-native-gpu.json"
Write-Host "Profiling native WGPU teapot at 800x600..."
& $geometryBenchmark @(
    "--gpu-surfel-teapot",
    "--commit-sha", $commitSha,
    "--build-profile", "release",
    "--gpu-surfel-teapot-output-dir", (Join-Path $qualityPath "teapot-images"),
    "--gpu-surfel-teapot-output", $teapotJson,
    "--gpu-surfel-teapot-width", "800",
    "--gpu-surfel-teapot-height", "600",
    "--gpu-surfel-teapot-warmup-frames", "$WarmupFrames",
    "--gpu-surfel-teapot-measure-frames", "$MeasureFrames"
)
if ($LASTEXITCODE -ne 0) {
    $failures.Add("native teapot profiling exited with code $LASTEXITCODE")
}

# 350k A/B isolates the Phase 9 pass-grouping change from the Phase 8 command stream.
$capacityJson = Join-Path $qualityPath "capacity-ab.json"
Write-Host "Profiling per-batch vs grouped passes at 350,000 surfels..."
& $geometryBenchmark @(
    "--gpu-surfel-capacity-smoke",
    "--commit-sha", $commitSha,
    "--build-profile", "release",
    "--gpu-surfel-smoke-warmup-frames", "$WarmupFrames",
    "--gpu-surfel-smoke-measure-frames", "$MeasureFrames",
    "--gpu-surfel-smoke-output", $capacityJson
)
if ($LASTEXITCODE -ne 0) {
    $failures.Add("350k native pass A/B profiling exited with code $LASTEXITCODE")
}

if (-not $SkipWindowMatrix) {
    # Same generated Pixel records, hidden SDL window, camera, light, and presentation
    # loop for legacy WGPU Pixel and native WGPU surfel modes.
    for ($run = 1; $run -le $RepeatRuns; $run++) {
        $runPath = Join-Path $matrixPath "run-$run"
        Write-Host "Running same-input CPU / legacy WGPU Pixel / native WGPU surfel matrix: run $run of $RepeatRuns..."
        & "python" @(
            "scripts/run_benchmarks.py",
            "--binary", $benchmarkWorker,
            "--renderers", "cpu,gpu,gpu-surfel",
            "--resolutions", "640x480,1280x720",
            "--sample-counts", "10000,100000,350000",
            "--scenes", "synthetic-sphere,high-overlap",
            "--warmup-frames", "$WarmupFrames",
            "--measure-frames", "$MeasureFrames",
            "--build-profile", "release",
            "--output-dir", $runPath
        )
        if ($LASTEXITCODE -ne 0) {
            $failures.Add("same-input window matrix run $run had one or more failures (exit $LASTEXITCODE)")
        }
    }

    if (-not $Skip1080p) {
        # Higher-resolution support is probed with the two GPU paths at medium/high loads.
        for ($run = 1; $run -le $RepeatRuns; $run++) {
            $runPath = Join-Path $matrixPath "1080p-run-$run"
            Write-Host "Probing 1920x1080 same-input GPU paths: run $run of $RepeatRuns..."
            & "python" @(
                "scripts/run_benchmarks.py",
                "--binary", $benchmarkWorker,
                "--renderers", "gpu,gpu-surfel",
                "--resolutions", "1920x1080",
                "--sample-counts", "100000,350000",
                "--scenes", "synthetic-sphere,high-overlap",
                "--warmup-frames", "$WarmupFrames",
                "--measure-frames", "$MeasureFrames",
                "--build-profile", "release",
                "--output-dir", $runPath
            )
            if ($LASTEXITCODE -ne 0) {
                $failures.Add("1920x1080 window matrix run $run had one or more failures (exit $LASTEXITCODE)")
            }
        }
    }
}

$reportPath = Join-Path $outputPath "REPORT.md"
Invoke-Checked "python" @(
    "scripts/summarize_phase9.py",
    "--quality-dir", $qualityPath,
    "--matrix-root", $matrixPath,
    "--capacity-json", $capacityJson,
    "--teapot-json", $teapotJson,
    "--output", $reportPath,
    "--commit", $commitSha
)

Write-Host "Phase 9 report: $reportPath"
Write-Host "Raw native captures and matrix repeats: $outputPath"
if ($failures.Count -gt 0) {
    $failurePath = Join-Path $outputPath "FAILURES.txt"
    $failures | Set-Content -Encoding utf8 $failurePath
    throw ("Phase 9 profiling completed with " + $failures.Count + " failed/unsupported configurations. See " + $failurePath + " and REPORT.md.")
}
