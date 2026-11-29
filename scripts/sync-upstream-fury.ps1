<#
.SYNOPSIS
    Inspects or exports filtered patches from upstream furyteamtop/fury-antidetect-browser.
.DESCRIPTION
    Tracks the synced upstream baseline in .upstream-fury-rev and excludes stock
    DonateBanner / custom App overlay conflicts when exporting a reviewable patch.
#>
param(
    [string]$TargetTag = "",
    [switch]$ExportPatch
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $RepoRoot

$RevFile = Join-Path $RepoRoot ".upstream-fury-rev"
$BaseTag = "v0.7.3"
if (Test-Path $RevFile) {
    $tagLine = Get-Content $RevFile | Where-Object { $_ -like "tag=*" } | Select-Object -First 1
    if ($tagLine) {
        $BaseTag = $tagLine.Substring(4).Trim()
    }
}

Write-Host "==> Fetching upstream fury tags..."
git fetch fury --tags
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ([string]::IsNullOrWhiteSpace($TargetTag)) {
    $TargetTag = (git tag -l "v*" --sort=-v:refname | Select-Object -First 1)
}
if ([string]::IsNullOrWhiteSpace($TargetTag)) {
    throw "No upstream tags found on remote 'fury'."
}

Write-Host "Synced baseline : $BaseTag"
Write-Host "Upstream target : $TargetTag"
if ($BaseTag -eq $TargetTag) {
    Write-Host "Already synced to $TargetTag."
    exit 0
}

Write-Host ""
Write-Host "==> Commits between $BaseTag and ${TargetTag}:"
git log --oneline "$BaseTag..$TargetTag"

Write-Host ""
Write-Host "==> Changed files:"
git diff --stat "$BaseTag" "$TargetTag"

if ($ExportPatch) {
    $OutDir = Join-Path $RepoRoot "dist-release"
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $PatchPath = Join-Path $OutDir "upstream-$BaseTag-to-$TargetTag.patch"
    # Exclude stock DonateBanner & lockfiles so custom UI and Rust/JS locks merge cleanly.
    git diff "$BaseTag" "$TargetTag" -- . `
        ':!desktop/src/components/DonateBanner.tsx' `
        ':!Cargo.lock' `
        ':!desktop/package-lock.json' | Set-Content -Path $PatchPath -Encoding UTF8
    Write-Host ""
    Write-Host "Filtered patch saved to: $PatchPath"
    Write-Host "Review it and run: git apply --3way `"$PatchPath`""
}
