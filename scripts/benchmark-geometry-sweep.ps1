[CmdletBinding()]
param(
    [double[]]$TargetErrors = @(0.18, 0.15, 0.08, 0.04),
    [string[]]$Shapes = @("sphere", "rounded-box", "capsule"),
    [int]$WarmupRuns = 2,
    [int]$MeasureRuns = 10,
    [int]$ReferenceSamples = 2048,
    [switch]$RenderComparison,
    [int]$RenderReferenceSamples = 65536,
    [double]$RenderPixelsPerWorldUnit = 64.0,
    [string]$OutputDirectory = "results/local/geometry-sweep"
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$benchmarkPath = Join-Path $repoRoot "target/release/geometry-benchmark.exe"

if ($WarmupRuns -lt 1) {
    throw "WarmupRuns must be at least 1."
}
if ($MeasureRuns -lt 1) {
    throw "MeasureRuns must be at least 1."
}
if ($ReferenceSamples -lt 1) {
    throw "ReferenceSamples must be at least 1."
}
if ($RenderReferenceSamples -lt 1 -or $RenderPixelsPerWorldUnit -le 0 -or [double]::IsNaN($RenderPixelsPerWorldUnit) -or [double]::IsInfinity($RenderPixelsPerWorldUnit)) {
    throw "Render reference samples and pixels-per-world-unit must be positive; projection scale must be finite."
}
$invalidTargets = @($TargetErrors | Where-Object {
    $_ -le 0 -or [double]::IsNaN($_) -or [double]::IsInfinity($_)
})
if ($TargetErrors.Count -eq 0 -or $invalidTargets.Count -gt 0) {
    throw "TargetErrors must contain only finite positive values."
}
$invalidShapes = @($Shapes | Where-Object {
    $_ -notin @("sphere", "rounded-box", "capsule")
})
if ($Shapes.Count -eq 0 -or $invalidShapes.Count -gt 0) {
    throw "Shapes may contain only sphere, rounded-box, and capsule."
}

if ([System.IO.Path]::IsPathRooted($OutputDirectory)) {
    $outputRoot = $OutputDirectory
} else {
    $outputRoot = Join-Path $repoRoot $OutputDirectory
}
New-Item -ItemType Directory -Path $outputRoot -Force | Out-Null

Push-Location $repoRoot
try {
    Write-Host "Building the release geometry benchmark..."
    & cargo build --release --bin geometry-benchmark
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
    if (-not (Test-Path -LiteralPath $benchmarkPath -PathType Leaf)) {
        throw "Benchmark executable was not created at $benchmarkPath"
    }

    $summaryRows = @()
    $runCount = $Shapes.Count * $TargetErrors.Count
    $runIndex = 0

    foreach ($shape in $Shapes) {
        foreach ($target in $TargetErrors) {
            $runIndex++
            $targetLabel = $target.ToString("0.00", [Globalization.CultureInfo]::InvariantCulture)
            $jsonPath = Join-Path $outputRoot "$shape-error-$targetLabel.json"

            Write-Host "[$runIndex/$runCount] $shape, target error $targetLabel"
            $benchmarkArgs = @(
                "--shape", $shape,
                "--target-error", $targetLabel,
                "--warmup-runs", "$WarmupRuns",
                "--measure-runs", "$MeasureRuns",
                "--reference-samples", "$ReferenceSamples",
                "--output", $jsonPath
            )

            if ($RenderComparison) {
                $renderDirectory = Join-Path $outputRoot "render/$shape-error-$targetLabel"
                $renderScale = $RenderPixelsPerWorldUnit.ToString("0.###", [Globalization.CultureInfo]::InvariantCulture)
                $benchmarkArgs += @(
                    "--render-comparison",
                    "--render-reference-samples", "$RenderReferenceSamples",
                    "--render-pixels-per-world-unit", $renderScale,
                    "--render-output", $renderDirectory
                )
            }

            $output = & $benchmarkPath @benchmarkArgs
            if ($LASTEXITCODE -ne 0) {
                throw "Benchmark failed for $shape at target error $targetLabel (exit code $LASTEXITCODE)."
            }

            $jsonText = $output -join [Environment]::NewLine
            try {
                $metrics = $jsonText | ConvertFrom-Json
            } catch {
                throw "Could not parse benchmark JSON for $shape at target error $targetLabel. Output: $jsonText"
            }

            $renderMetrics = $metrics.render_comparison
            $summaryRows += [PSCustomObject]@{
                Shape = $metrics.shape
                TargetError = $metrics.target_error
                ReferenceSamples = $metrics.reference_surface_samples
                GenerationMeanMs = $metrics.generation_ms.mean
                GenerationMedianMs = $metrics.generation_ms.median
                GenerationP95Ms = $metrics.generation_ms.p95
                SurfelCount = $metrics.surfel_count
                MaximumLeafDiagonal = $metrics.maximum_leaf_diagonal
                SurfelAllocationKiB = [Math]::Round($metrics.surfel_allocation_bytes / 1KB, 2)
                CoverageMean = $metrics.coverage_distance.mean
                CoverageP95 = $metrics.coverage_distance.p95
                CoverageMax = $metrics.coverage_distance.max
                WithinTargetPercent = [Math]::Round(100.0 * $metrics.coverage_within_target_error_fraction, 2)
                MaxCoverageOverTarget = $metrics.coverage_max_distance_over_target_error
                MaximumSurfaceResidual = $metrics.maximum_surface_residual
                RenderMaskIoU = if ($null -ne $renderMetrics) { $renderMetrics.mask_iou } else { $null }
                RenderReferenceRecall = if ($null -ne $renderMetrics) { $renderMetrics.reference_recall } else { $null }
                RenderSurfelPrecision = if ($null -ne $renderMetrics) { $renderMetrics.surfel_precision } else { $null }
                ReferenceRenderMeanMs = if ($null -ne $renderMetrics) { $renderMetrics.reference_render_ms.mean } else { $null }
                SurfelRenderMeanMs = if ($null -ne $renderMetrics) { $renderMetrics.surfel_render_ms.mean } else { $null }
                JsonFile = $jsonPath
            }
        }
    }

    $csvPath = Join-Path $outputRoot "summary.csv"
    $summaryRows |
        Sort-Object Shape, TargetError -Descending |
        Export-Csv -LiteralPath $csvPath -NoTypeInformation -Encoding UTF8

    Write-Host ""
    Write-Host "Geometry quality sweep complete."
    Write-Host "JSON results: $outputRoot"
    Write-Host "CSV summary:  $csvPath"
    $summaryRows |
        Sort-Object Shape, TargetError -Descending |
        Format-Table Shape, TargetError, MaximumLeafDiagonal, GenerationMeanMs, SurfelCount, CoverageP95, CoverageMax, WithinTargetPercent, RenderMaskIoU, RenderReferenceRecall, RenderSurfelPrecision -AutoSize
}
finally {
    Pop-Location
}
