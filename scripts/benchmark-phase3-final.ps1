[CmdletBinding()]
param(
    [string[]]$Shapes = @("sphere", "rounded-box", "capsule"),
    [int[]]$SdfResolutions = @(32, 64, 128),
    [double]$TargetError = 0.15,
    [int]$WarmupRuns = 2,
    [int]$MeasureRuns = 5,
    [int]$SdfQueryCount = 65536,
    [int]$SdfQueryWarmupRuns = 2,
    [int]$SdfQueryMeasureRuns = 10,
    [int]$CacheUpdateMeasureRuns = 5,
    [string]$OutputDirectory = "results/local/phase3-final"
)

$ErrorActionPreference = "Stop"
$culture = [Globalization.CultureInfo]::InvariantCulture

if ($TargetError -le 0 -or [double]::IsNaN($TargetError) -or [double]::IsInfinity($TargetError)) {
    throw "TargetError must be finite and positive."
}
if ($WarmupRuns -lt 1 -or $MeasureRuns -lt 1) {
    throw "WarmupRuns and MeasureRuns must be positive."
}
if ($SdfQueryCount -lt 1 -or $SdfQueryWarmupRuns -lt 1 -or $SdfQueryMeasureRuns -lt 1) {
    throw "SDF query count/measurement settings are invalid."
}
if ($CacheUpdateMeasureRuns -lt 1) {
    throw "CacheUpdateMeasureRuns must be positive."
}
$invalidShapes = @($Shapes | Where-Object { $_ -notin @("sphere", "rounded-box", "capsule") })
if ($Shapes.Count -eq 0 -or $invalidShapes.Count -gt 0) {
    throw "Shapes may contain only sphere, rounded-box, and capsule."
}
$invalidResolutions = @($SdfResolutions | Where-Object { $_ -lt 2 })
if ($SdfResolutions.Count -eq 0 -or $invalidResolutions.Count -gt 0) {
    throw "SdfResolutions must contain integers >= 2."
}
if (@($SdfResolutions | Select-Object -Unique).Count -ne $SdfResolutions.Count) {
    throw "SdfResolutions must be unique."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
if ([System.IO.Path]::IsPathRooted($OutputDirectory)) {
    $outputRoot = $OutputDirectory
} else {
    $outputRoot = Join-Path $repoRoot $OutputDirectory
}
New-Item -ItemType Directory -Path $outputRoot -Force | Out-Null
$benchmarkPath = Join-Path $repoRoot "target/release/geometry-benchmark.exe"

Push-Location $repoRoot
try {
    Write-Host "Building release geometry benchmark..."
    & cargo build --release --bin geometry-benchmark
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
    if (-not (Test-Path -LiteralPath $benchmarkPath -PathType Leaf)) {
        throw "Benchmark executable was not created: $benchmarkPath"
    }

    $rows = @()
    $shapeIndex = 0
    foreach ($shape in $Shapes) {
        $shapeIndex++
        $target = $TargetError.ToString("0.###", $culture)
        $sdfResolutionText = $SdfResolutions -join ","
        $jsonPath = Join-Path $outputRoot "$shape.json"
        Write-Host "[$shapeIndex/$($Shapes.Count)] ${shape}: sampled-grid baseline + cache update"

        $benchmarkArgs = @(
            "--shape", $shape,
            "--target-error", $target,
            "--warmup-runs", "$WarmupRuns",
            "--measure-runs", "$MeasureRuns",
            "--sampled-sdf-comparison",
            "--sdf-resolutions", $sdfResolutionText,
            "--sdf-query-count", "$SdfQueryCount",
            "--sdf-query-warmup-runs", "$SdfQueryWarmupRuns",
            "--sdf-query-measure-runs", "$SdfQueryMeasureRuns",
            "--cache-update-comparison",
            "--cache-update-measure-runs", "$CacheUpdateMeasureRuns",
            "--output", $jsonPath
        )

        $output = & $benchmarkPath @benchmarkArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Benchmark failed for $shape (exit code $LASTEXITCODE): $($output -join [Environment]::NewLine)"
        }

        $jsonText = $output -join [Environment]::NewLine
        try {
            $metrics = $jsonText | ConvertFrom-Json
        } catch {
            throw "Could not parse benchmark JSON for $shape. Output: $jsonText"
        }

        $rows += [PSCustomObject]@{
            Shape = $shape
            Comparison = "adaptive-surfel-generation"
            Resolution = $null
            Samples = $metrics.surfel_count
            StorageBytes = $metrics.surfel_allocation_bytes
            BuildMeanMs = $metrics.generation_ms.mean
            SourceQueryMeanMs = $null
            GridQueryMeanMs = $null
            GridSpeedupVsTree = $null
            MeanAbsFieldError = $null
            P95AbsFieldError = $null
            MaxAbsFieldError = $null
            InvalidationMeanMs = $null
            RebuildMeanMs = $null
            JsonFile = $jsonPath
        }

        foreach ($case in $metrics.sampled_sdf_comparison.cases) {
            $rows += [PSCustomObject]@{
                Shape = $shape
                Comparison = $case.fixture
                Resolution = ($case.resolution -join "x")
                Samples = $case.grid_sample_count
                StorageBytes = $case.grid_allocation_bytes
                BuildMeanMs = $case.grid_build_ms
                SourceQueryMeanMs = $case.source_tree_query_ms.mean
                GridQueryMeanMs = $case.sampled_grid_query_ms.mean
                GridSpeedupVsTree = $case.sampled_grid_speedup_vs_tree
                MeanAbsFieldError = $case.interpolation_error.mean_absolute
                P95AbsFieldError = $case.interpolation_error.p95_absolute
                MaxAbsFieldError = $case.interpolation_error.max_absolute
                InvalidationMeanMs = $null
                RebuildMeanMs = $null
                JsonFile = $jsonPath
            }
        }

        $cache = $metrics.cache_update_comparison
        $rows += [PSCustomObject]@{
            Shape = $shape
            Comparison = "whole-object-cache-update"
            Resolution = $null
            Samples = $cache.final_surfel_count
            StorageBytes = $cache.final_surfel_payload_bytes
            BuildMeanMs = $cache.initial_build_ms
            SourceQueryMeanMs = $null
            GridQueryMeanMs = $null
            GridSpeedupVsTree = $null
            MeanAbsFieldError = $null
            P95AbsFieldError = $null
            MaxAbsFieldError = $null
            InvalidationMeanMs = $cache.invalidation_ms.mean
            RebuildMeanMs = $cache.rebuild_ms.mean
            JsonFile = $jsonPath
        }
        Write-Host "  JSON: $jsonPath"
    }

    $csvPath = Join-Path $outputRoot "phase3-final-summary.csv"
    $rows | Export-Csv -LiteralPath $csvPath -NoTypeInformation -Encoding UTF8
    Write-Host ""
    Write-Host "Phase 3 comparison benchmark complete."
    Write-Host "JSON directory: $outputRoot"
    Write-Host "CSV summary: $csvPath"
    $rows | Format-Table Shape, Comparison, Resolution, Samples, StorageBytes, BuildMeanMs, GridQueryMeanMs, GridSpeedupVsTree, MeanAbsFieldError, RebuildMeanMs -AutoSize
}
finally {
    Pop-Location
}
