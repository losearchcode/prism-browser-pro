<#
.SYNOPSIS
    Builds a Windows portable release package (.zip + latest-portable.json) for Prism Browser Pro.
.DESCRIPTION
    Packages fury-desktop.exe, fury-agent.exe, and mz-net-gateway.exe into
    dist-release/prism-browser-pro-<version>-windows-x64-portable.zip and generates
    latest-portable.json with mandatory SHA-256 checksum (plus optional minisign signature).
#>
param(
    [string]$Version = "",
    [string]$Repo = "",
    [string]$Pubkey = "",
    [string]$MinisignSecretKey = "",
    [string]$Notes = "Prism Browser Pro portable update",
    [switch]$RebuildGateway
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $RepoRoot

. (Join-Path $RepoRoot "scripts\use-project-cache.ps1")

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not read workspace version from Cargo.toml"
    }
}

$ReleaseTag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
$env:PRISM_APP_VERSION = $Version.TrimStart("v")

if (-not [string]::IsNullOrWhiteSpace($Repo)) {
    $env:PRISM_UPDATE_REPO = $Repo.Trim()
}
if (-not [string]::IsNullOrWhiteSpace($Pubkey)) {
    $env:PRISM_UPDATER_PUBKEY = $Pubkey.Trim()
}

$GwBin = Join-Path $RepoRoot "services\net-gateway\bin\mz-net-gateway.exe"
if ($RebuildGateway -or -not (Test-Path $GwBin)) {
    if (Test-Path (Join-Path $RepoRoot "services\net-gateway\go.mod")) {
        Write-Host "==> Building mz-net-gateway.exe (Go)"
        Push-Location (Join-Path $RepoRoot "services\net-gateway")
        try {
            $env:CGO_ENABLED = "0"
            go build -tags "with_quic,with_utls,with_wireguard" -ldflags="-s -w" -o $GwBin .\cmd\gateway
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }
}

Write-Host "==> Building fury-agent.exe (Release)"
cargo build --release -p fury-agent
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Building standalone fury-desktop.exe via Tauri CLI"
Push-Location (Join-Path $RepoRoot "desktop")
try {
    npx tauri build --no-bundle
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

$DesktopExe = Join-Path $RepoRoot "target\release\fury-desktop.exe"
$AgentExe = Join-Path $RepoRoot "target\release\fury-agent.exe"
$ReleaseGwExe = Join-Path $RepoRoot "target\release\mz-net-gateway.exe"
if (Test-Path $GwBin) {
    Copy-Item -Force $GwBin $ReleaseGwExe
}

foreach ($f in @($DesktopExe, $AgentExe, $ReleaseGwExe)) {
    if (-not (Test-Path $f)) {
        throw "Missing required release binary: $f"
    }
}

$OutDir = Join-Path $RepoRoot "dist-release"
$StageDir = Join-Path $OutDir "stage"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item -Force $DesktopExe (Join-Path $StageDir "fury-desktop.exe")
Copy-Item -Force $AgentExe (Join-Path $StageDir "fury-agent.exe")
Copy-Item -Force $ReleaseGwExe (Join-Path $StageDir "mz-net-gateway.exe")

$ZipName = "prism-browser-pro-$Version-windows-x64-portable.zip"
$ZipPath = Join-Path $OutDir $ZipName
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
Remove-Item -Recurse -Force $StageDir

$Sha256 = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$Signature = $null
if (-not [string]::IsNullOrWhiteSpace($MinisignSecretKey) -and (Test-Path $MinisignSecretKey)) {
    Write-Host "==> Signing $ZipName with minisign"
    minisign -S -s $MinisignSecretKey -m $ZipPath -x "$ZipPath.minisig"
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $Signature = (Get-Content "$ZipPath.minisig" -Raw).Trim()
}

$DownloadUrl = if ([string]::IsNullOrWhiteSpace($Repo)) {
    "https://github.com/losearchcode/prism-browser-pro/releases/download/$ReleaseTag/$ZipName"
} else {
    "https://github.com/$($Repo.Trim())/releases/download/$ReleaseTag/$ZipName"
}
$ReleasePage = if ([string]::IsNullOrWhiteSpace($Repo)) {
    "https://github.com/losearchcode/prism-browser-pro/releases/tag/$ReleaseTag"
} else {
    "https://github.com/$($Repo.Trim())/releases/tag/$ReleaseTag"
}

$UpstreamRev = "0.7.5"
$RevFile = Join-Path $RepoRoot ".upstream-fury-rev"
if (Test-Path $RevFile) {
    $line = Get-Content $RevFile | Where-Object { $_ -like "tag=*" } | Select-Object -First 1
    if ($line) { $UpstreamRev = $line.Substring(4).TrimStart("v") }
}

$Manifest = [ordered]@{
    version           = $Version
    upstream_baseline = $UpstreamRev
    pub_date          = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    release_url       = $ReleasePage
    notes             = $Notes
    platforms         = [ordered]@{
        "windows-x86_64" = [ordered]@{
            url       = $DownloadUrl
            sha256    = $Sha256
            signature = $Signature
        }
    }
}

$ManifestPath = Join-Path $OutDir "latest-portable.json"
$Manifest | ConvertTo-Json -Depth 6 | Set-Content -Path $ManifestPath -Encoding UTF8

Write-Host ""
Write-Host "Portable release package built:"
Write-Host "  ZIP      : $ZipPath"
Write-Host "  SHA-256  : $Sha256"
Write-Host "  Manifest : $ManifestPath"
