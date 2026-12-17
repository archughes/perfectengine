[CmdletBinding()]
param(
    # Skip the confirmation prompt.
    [switch]$Force,

    # Show what would be removed without deleting anything.
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$targetPath = Join-Path $repoRoot "target"

function Format-Size {
    param([long]$Bytes)

    if ($Bytes -ge 1GB) { return ("{0:N2} GB" -f ($Bytes / 1GB)) }
    if ($Bytes -ge 1MB) { return ("{0:N2} MB" -f ($Bytes / 1MB)) }
    if ($Bytes -ge 1KB) { return ("{0:N2} KB" -f ($Bytes / 1KB)) }
    return "$Bytes bytes"
}

if (-not (Test-Path -LiteralPath $targetPath -PathType Container)) {
    Write-Host "No project build directory found. Nothing to clean."
    return
}

Write-Host "Project: $repoRoot"
Write-Host "Build artifacts: $targetPath"

$files = Get-ChildItem -LiteralPath $targetPath -File -Recurse -Force
[long]$totalBytes = ($files | Measure-Object -Property Length -Sum).Sum
Write-Host "Space currently used: $(Format-Size -Bytes $totalBytes)"

if ($DryRun) {
    Write-Host "Dry run: no files were removed."
    return
}

if (-not $Force) {
    $answer = Read-Host "Remove this project's target directory with 'cargo clean'? [y/N]"
    if ($answer -notin @("y", "Y", "yes", "YES", "Yes")) {
        Write-Host "Cancelled. No files were removed."
        return
    }
}

Push-Location $repoRoot
try {
    & cargo clean
    if ($LASTEXITCODE -ne 0) {
        throw "cargo clean failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

Write-Host "Removed $(Format-Size -Bytes $totalBytes) of project build artifacts."
Write-Host "Source files, Cargo.toml, Cargo.lock, and the global Cargo registry cache were left untouched."
