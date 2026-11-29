<#
.SYNOPSIS
    Activate project-pinned Node, Rust, and Go toolchains with caches inside <repo>\.cache\.
.DESCRIPTION
    Dot-source this script from PowerShell before running node/pnpm/cargo/go commands:
        . .\scripts\use-project-cache.ps1
#>

$repoRoot = Split-Path -Parent $PSScriptRoot
$cacheRoot = Join-Path $repoRoot ".cache"

$pnpmStore = Join-Path $cacheRoot "pnpm-store"
$npmCache = Join-Path $cacheRoot "npm-cache"
$cargoHome = Join-Path $cacheRoot "cargo"
$goModCache = Join-Path $cacheRoot "go-mod"
$goBuildCache = Join-Path $cacheRoot "go-build"

foreach ($dir in @($cacheRoot, $pnpmStore, $npmCache, $cargoHome, $goModCache, $goBuildCache)) {
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
}

$env:PNPM_CONFIG_STORE_DIR = $pnpmStore
$env:npm_config_cache = $npmCache
$env:CARGO_HOME = $cargoHome
$env:GOMODCACHE = $goModCache
$env:GOCACHE = $goBuildCache

function Prepend-SessionPath([string]$dirPath) {
    if (-not $dirPath -or -not (Test-Path -LiteralPath $dirPath)) {
        return
    }
    $entries = @($env:PATH -split ";" | Where-Object { $_ -ne "" -and $_ -ne $dirPath })
    $env:PATH = (@($dirPath) + $entries) -join ";"
}

# 1. Prepend project-pinned Node/pnpm from .nvmrc (avoids UAC from `nvm use`)
$nvmrcPath = Join-Path $repoRoot ".nvmrc"
$nvmHome = if ($env:NVM_HOME) { $env:NVM_HOME } else { "F:\nvm" }
if (Test-Path -LiteralPath $nvmrcPath) {
    $nodeVer = (Get-Content -LiteralPath $nvmrcPath -TotalCount 1).Trim()
    if ($nodeVer) {
        $nodeDir = Join-Path $nvmHome $nodeVer
        Prepend-SessionPath $nodeDir
    }
}

# 2. Ensure Go and Rust/Cargo binaries are on session PATH
$goBin = Join-Path $env:LOCALAPPDATA "Programs\go\bin"
Prepend-SessionPath $goBin

$defaultCargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
Prepend-SessionPath $defaultCargoBin

$nodeCmd = Get-Command node -ErrorAction SilentlyContinue
$pnpmCmd = Get-Command pnpm -ErrorAction SilentlyContinue
$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
$goCmd = Get-Command go -ErrorAction SilentlyContinue

Write-Host "Project toolchain & cache environment active for $repoRoot" -ForegroundColor Green
Write-Host "  Node       = $(if ($nodeCmd) { $nodeCmd.Source } else { 'not found' })"
Write-Host "  pnpm       = $(if ($pnpmCmd) { $pnpmCmd.Source } else { 'not found' })"
Write-Host "  Cargo      = $(if ($cargoCmd) { $cargoCmd.Source } else { 'not found' })"
Write-Host "  Go         = $(if ($goCmd) { $goCmd.Source } else { 'not found' })"
Write-Host "  PNPM_STORE = $env:PNPM_CONFIG_STORE_DIR"
Write-Host "  CARGO_HOME = $env:CARGO_HOME"
Write-Host "  GOMODCACHE = $env:GOMODCACHE"
Write-Host "  GOCACHE    = $env:GOCACHE"
