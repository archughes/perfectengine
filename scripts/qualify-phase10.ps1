[CmdletBinding()]
param(
    [ValidateRange(2, 100)]
    [int]$SmokeFrames = 4,
    [ValidateRange(320, 4096)]
    [int]$ResizeWidth = 640,
    [ValidateRange(240, 4096)]
    [int]$ResizeHeight = 480,
    [switch]$AllowGpuFallback
)

$ErrorActionPreference = "Stop"

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$Program,
        [Parameter(Mandatory = $true)][string[]]$Arguments
    )

    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program failed with exit code $LASTEXITCODE"
    }
}

Write-Host "Phase 10: running all-target tests..."
Invoke-Checked -Program "cargo" -Arguments @("test", "--all-targets")

Write-Host "Phase 10: building the interactive application..."
Invoke-Checked -Program "cargo" -Arguments @("build", "--release", "--bin", "perfectengine")

$executable = Join-Path (Get-Location) "target\release\perfectengine.exe"
if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
    throw "Release application binary not found: $executable"
}

$modes = @(
    "legacy-gpu",
    "legacy-cpu",
    "surfel-cpu",
    "surfel-gpu"
)

foreach ($mode in $modes) {
    Write-Host ""
    Write-Host "Phase 10 interactive smoke: $mode"
    $arguments = @(
        "renderer=$mode",
        "renderer-smoke",
        "smoke-test-frames=$SmokeFrames",
        "smoke-test-resize=$($ResizeWidth)x$($ResizeHeight)",
        "gpu-info"
    )
    $output = & $executable @arguments 2>&1
    $exitCode = $LASTEXITCODE
    $output | ForEach-Object { Write-Host $_ }

    if ($exitCode -ne 0) {
        throw "Renderer smoke test '$mode' failed with exit code $exitCode"
    }

    $outputText = $output -join "`n"
    if ($outputText -notmatch "SMOKE RESIZE: $($ResizeWidth)x$($ResizeHeight) applied\.") {
        throw "Renderer smoke test '$mode' did not report the requested resize."
    }
    if ($outputText -notmatch "SMOKE TEST COMPLETE: $SmokeFrames frames rendered") {
        throw "Renderer smoke test '$mode' did not complete the requested frame count."
    }
    if ($outputText -match "Ignoring resize to") {
        throw "Renderer smoke test '$mode' rejected the requested resize."
    }

    if (-not $AllowGpuFallback -and $mode -in @("legacy-gpu", "surfel-gpu") -and $outputText -match "RENDERER FALLBACK:") {
        throw "Renderer '$mode' fell back to CPU on this target. Review the adapter/limit message; use -AllowGpuFallback only to validate fallback operation."
    }
}

Write-Host ""
Write-Host "Phase 10 renderer smoke suite passed for all four modes."
