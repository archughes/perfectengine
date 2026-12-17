[CmdletBinding()]
param(
    [switch]$SkipBenchmarks
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    Write-Host "Phase 3: all-target compile check"
    & cargo check --all-targets
    if ($LASTEXITCODE -ne 0) {
        throw "cargo check --all-targets failed with exit code $LASTEXITCODE"
    }

    $testBinaries = @(
        "perfectengine",
        "perfectengine-benchmark",
        "geometry-benchmark"
    )
    foreach ($binary in $testBinaries) {
        Write-Host ""
        Write-Host "Phase 3: tests for $binary"
        & cargo test --bin $binary
        if ($LASTEXITCODE -ne 0) {
            throw "cargo test --bin $binary failed with exit code $LASTEXITCODE"
        }
    }

    if (-not $SkipBenchmarks) {
        Write-Host ""
        Write-Host "Phase 3: sampled-grid and cache-update benchmarks"
        $benchmarkScript = Join-Path $PSScriptRoot "benchmark-phase3-final.ps1"
        & $benchmarkScript
        if ($LASTEXITCODE -ne 0) {
            throw "Phase 3 benchmark runner failed with exit code $LASTEXITCODE"
        }
    }

    Write-Host ""
    Write-Host "Phase 3 validation batch completed successfully."
}
finally {
    Pop-Location
}
