$ErrorActionPreference = "Stop"

if (-not (Test-Path "Cargo.toml")) {
    throw "Run this script from the PerfectEngine repository root."
}

function Invoke-CargoStep {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name,
        [Parameter(Mandatory = $true)]
        [string[]]$CargoArguments
    )

    Write-Host ""
    Write-Host "=== $Name ===" -ForegroundColor Cyan
    & cargo @CargoArguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Name failed with exit code $LASTEXITCODE."
    }
}

Invoke-CargoStep -Name "Check all targets" -CargoArguments @("check", "--all-targets")
Invoke-CargoStep -Name "PerfectEngine tests" -CargoArguments @("test", "--bin", "perfectengine")
Invoke-CargoStep -Name "Renderer benchmark tests" -CargoArguments @("test", "--bin", "perfectengine-benchmark")
Invoke-CargoStep -Name "Geometry benchmark tests" -CargoArguments @("test", "--bin", "geometry-benchmark")
Invoke-CargoStep -Name "Release application build" -CargoArguments @("build", "--release")

Write-Host ""
Write-Host "Phase 6 compile and test batch passed." -ForegroundColor Green
Write-Host "Next, launch the direct surfel demo and the WGPU Pixel-adapter comparison as documented in PHASE_6_PLAN.md."
