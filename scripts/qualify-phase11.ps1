[CmdletBinding()]
param(
    [string]$OutputRoot = "results/phase11",
    [ValidateRange(2, 100)][int]$SmokeFrames = 4,
    [ValidateRange(64, 4096)][int]$ResizeWidth = 320,
    [ValidateRange(64, 4096)][int]$ResizeHeight = 240,
    [switch]$SkipSecondVisualPass,
    [switch]$AllowGpuFallback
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

function Invoke-RendererSmoke {
    param([string]$Executable, [string]$Mode, [bool]$ForceFallback)
    $arguments = @(
        "renderer=$Mode", "renderer-smoke",
        "smoke-test-frames=$SmokeFrames",
        "smoke-test-resize=$($ResizeWidth)x$($ResizeHeight)",
        "gpu-info"
    )
    if ($ForceFallback) { $arguments += "force-gpu-fallback" }

    Write-Host "Phase 11 smoke: $Mode (forced fallback: $ForceFallback)"
    $output = & $Executable @arguments 2>&1
    $exitCode = $LASTEXITCODE
    $output | ForEach-Object { Write-Host $_ }
    if ($exitCode -ne 0) { throw "$Mode smoke failed with exit code $exitCode" }

    $text = $output -join "`n"
    if ($text -notmatch "SMOKE RESIZE: $($ResizeWidth)x$($ResizeHeight) applied\.") {
        throw "$Mode did not report the requested resize."
    }
    if ($text -notmatch "SMOKE TEST COMPLETE: $SmokeFrames frames rendered") {
        throw "$Mode did not complete the requested frames."
    }
    if (-not $ForceFallback -and -not $AllowGpuFallback -and
        $Mode -in @("legacy-gpu", "surfel-gpu") -and $text -match "RENDERER FALLBACK:") {
        throw "$Mode unexpectedly fell back to CPU. Inspect adapter/device-limit diagnostics."
    }
    if ($ForceFallback) {
        if ($text -notmatch "RENDERER FALLBACK: forced smoke-test fallback\.") {
            throw "$Mode did not enter its forced fallback path."
        }
        $expected = if ($Mode -eq "legacy-gpu") {
            "using legacy CPU Pixel renderer"
        } else {
            "using CPU oriented-surfel reference renderer"
        }
        if ($text -notmatch [regex]::Escape($expected)) {
            throw "$Mode selected the wrong fallback; expected '$expected'."
        }
    }
}

$commit = (& git rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($commit)) {
    throw "Could not determine the current commit."
}
$branch = (& git branch --show-current).Trim()
if ($LASTEXITCODE -ne 0) { throw "Could not determine the current branch." }
if ($branch -ne "phase/11-renderer-stabilization") {
    throw "Run Phase 11 from phase/11-renderer-stabilization; current branch is '$branch'."
}

$outputPath = Join-Path $repoRoot $OutputRoot
New-Item -ItemType Directory -Force -Path $outputPath | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $outputPath "diagnostics") | Out-Null
Write-Host "Phase 11 commit: $commit"

# The Phase 8 harness owns the established CPU/GPU parity metrics and thresholds.
# Two independent output roots allow exact image-hash repeatability checks.
$pass1 = Join-Path $OutputRoot "quality/pass-1"
Invoke-Checked "powershell" @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
    (Join-Path $PSScriptRoot "qualify-phase8.ps1"), "-OutputRoot", $pass1)

# Add Phase 11 fixtures through the existing CPU/GPU comparison and metric pipeline.
$geometryBenchmark = Join-Path $repoRoot "target/release/geometry-benchmark.exe"
if (-not (Test-Path -LiteralPath $geometryBenchmark -PathType Leaf)) {
    throw "Release geometry benchmark binary not found: $geometryBenchmark"
}

$fixtures = @(
    [pscustomobject]@{ Name = "hard-edge-box"; Category = "hard_edges" },
    [pscustomobject]@{ Name = "narrow-bevel-box"; Category = "hard_edges" },
    [pscustomobject]@{ Name = "thin-cross"; Category = "thin_geometry" },
    [pscustomobject]@{ Name = "thin-strip"; Category = "thin_geometry" },
    [pscustomobject]@{ Name = "thin-limit-slab"; Category = "thin_geometry" },
    [pscustomobject]@{ Name = "thin-rod"; Category = "thin_geometry" },
    [pscustomobject]@{ Name = "concave-notch"; Category = "concave_geometry" },
    [pscustomobject]@{ Name = "overlap-lobes"; Category = "overlapping_surfaces" },
    [pscustomobject]@{ Name = "independent-overlap-layers"; Category = "overlapping_surfaces" },
    [pscustomobject]@{ Name = "depth-scale"; Category = "depth_and_scale" },
    [pscustomobject]@{ Name = "small-detail"; Category = "depth_and_scale" },
    [pscustomobject]@{ Name = "lighting-material"; Category = "lighting" },
    [pscustomobject]@{ Name = "procedural-object-scene"; Category = "production_scene" },
    [pscustomobject]@{ Name = "coplanar-depth-tie"; Category = "depth_ties" },
    [pscustomobject]@{ Name = "translucent-single-layer"; Category = "transparency" },
    [pscustomobject]@{ Name = "scale-sweep"; Category = "scale_sweep" },
    [pscustomobject]@{ Name = "closed-cavity-shell"; Category = "closed_cavities" },
    [pscustomobject]@{ Name = "enclosed-channel"; Category = "interior_channels" }
)

$visualPasses = @("pass-1")
if (-not $SkipSecondVisualPass) { $visualPasses += "pass-2" }
foreach ($pass in $visualPasses) {
    foreach ($fixture in $fixtures) {
        $fixtureDirectory = Join-Path $OutputRoot "quality/$pass/phase11-fixtures/$($fixture.Category)"
        New-Item -ItemType Directory -Force -Path (Join-Path $repoRoot $fixtureDirectory) | Out-Null
        $jsonPath = Join-Path $fixtureDirectory "$($fixture.Name)-gpu.json"
        $samplingPath = Join-Path $fixtureDirectory "$($fixture.Name)-sampling.json"
        $arguments = @(
            "--shape", $fixture.Name,
            "--commit-sha", $commit,
            "--build-profile", "release",
            "--target-error", "0.15",
            "--bounds-extent", "1.5",
            "--warmup-runs", "2",
            "--measure-runs", "10",
            "--reference-samples", "2048",
            "--gpu-surfel-comparison",
            "--gpu-surfel-output", $jsonPath,
            "--gpu-surfel-warmup-frames", "2",
            "--gpu-surfel-measure-frames", "10",
            "--render-width", "512",
            "--render-height", "512",
            "--render-pixels-per-world-unit", "64",
            "--output", $samplingPath
        )
        Write-Host "Phase 11 fixture ($pass): $($fixture.Name)"
        Invoke-Checked $geometryBenchmark $arguments
    }
}

if (-not $SkipSecondVisualPass) {
    $pass2 = Join-Path $OutputRoot "quality/pass-2"
    Invoke-Checked "powershell" @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
        (Join-Path $PSScriptRoot "qualify-phase8.ps1"), "-OutputRoot", $pass2)

    $firstImages = Get-ChildItem -LiteralPath (Join-Path $repoRoot $pass1) -Recurse -File -Filter "*.png" |
        ForEach-Object {
            [pscustomobject]@{
                Relative = $_.FullName.Substring((Join-Path $repoRoot $pass1).Length).TrimStart([char[]]@('\', '/'))
                Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
            }
        } | Sort-Object Relative
    $secondImages = Get-ChildItem -LiteralPath (Join-Path $repoRoot $pass2) -Recurse -File -Filter "*.png" |
        ForEach-Object {
            [pscustomobject]@{
                Relative = $_.FullName.Substring((Join-Path $repoRoot $pass2).Length).TrimStart([char[]]@('\', '/'))
                Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
            }
        } | Sort-Object Relative

    $determinismPath = Join-Path $outputPath "diagnostics/image-determinism.json"
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $determinismPath) | Out-Null
    $firstMap = @{}
    foreach ($item in $firstImages) { $firstMap[$item.Relative] = $item.Hash }
    $mismatches = @()
    foreach ($item in $secondImages) {
        if (-not $firstMap.ContainsKey($item.Relative) -or $firstMap[$item.Relative] -ne $item.Hash) {
            $mismatches += $item.Relative
        }
    }
    $missing = @($firstImages | Where-Object { $_.Relative -notin @($secondImages.Relative) } | ForEach-Object Relative)
    $determinism = [ordered]@{
        commit = $commit
        pass1_image_count = $firstImages.Count
        pass2_image_count = $secondImages.Count
        mismatched_or_unexpected_images = $mismatches
        missing_images = $missing
        identical = ($firstImages.Count -gt 0 -and $firstImages.Count -eq $secondImages.Count -and
            $mismatches.Count -eq 0 -and $missing.Count -eq 0)
    }
    $determinism | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 $determinismPath
    if (-not $determinism.identical) {
        throw "Repeated Phase 8 captures differ. Review $determinismPath."
    }
}

Invoke-Checked "cargo" @("test", "--all-targets")
Invoke-Checked "cargo" @("build", "--release", "--bin", "perfectengine")
$executable = Join-Path $repoRoot "target/release/perfectengine.exe"
if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
    throw "Release application binary not found: $executable"
}

foreach ($mode in @("legacy-gpu", "legacy-cpu", "surfel-cpu", "surfel-gpu")) {
    Invoke-RendererSmoke $executable $mode $false
}
foreach ($mode in @("legacy-gpu", "surfel-gpu")) {
    Invoke-RendererSmoke $executable $mode $true
}

Invoke-Checked "python" @(
    "scripts/summarize_phase11.py",
    "--quality-root", (Join-Path $OutputRoot "quality/pass-1/phase11-fixtures"),
    "--output", (Join-Path $OutputRoot "REPORT.md"),
    "--commit", $commit
)

$legacyArtifacts = @(
    "results/phase8/REPORT.md",
    "results/phase9/REPORT.md"
)
$artifactInventory = foreach ($relative in $legacyArtifacts) {
    $path = Join-Path $repoRoot $relative
    [pscustomobject]@{
        path = $relative
        available = (Test-Path -LiteralPath $path -PathType Leaf)
        length_bytes = if (Test-Path -LiteralPath $path -PathType Leaf) {
            (Get-Item -LiteralPath $path).Length
        } else { $null }
    }
}
$artifactInventory | ConvertTo-Json -Depth 4 |
    Set-Content -Encoding utf8 (Join-Path $outputPath "diagnostics/historical-artifact-inventory.json")

Write-Host ""
Write-Host "Automated Phase 11 baseline passed."
Write-Host "IMPORTANT: this does not complete manual image review or interactive camera/light/minimize/restore checks."
Write-Host "Review both historical reports/captures and the new quality images before accepting Phase 11."
Write-Host "Results: $outputPath"
