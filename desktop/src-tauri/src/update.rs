// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! Portable in-place self-updater + read-only upstream Fury baseline tracker.
//!
//! Why portable in-place rather than upstream NSIS:
//! - Customized builds keep kernels and data in their own folder instead of
//!   installing into stock Fury's C: paths or overwriting custom features with
//!   upstream binaries.
//! - Update downloads use `state.http()`, which honors `ClientNetworkSettings`
//!   (system proxy / custom proxy / direct).
//! - Updates must verify SHA-256 (and optional minisign signature when configured),
//!   extract inside `<exe_dir>/_update_staging/` with Zip-Slip protection, stop
//!   background processes cleanly, swap binaries with backup + rollback safety,
//!   and relaunch `<exe_dir>/fury-desktop.exe`.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Upstream Fury source revision currently merged into this workspace.
pub const UPSTREAM_FURY_BASELINE: &str = "0.7.5";

/// Default GitHub repository hosting Prism Browser Pro portable updates.
pub const DEFAULT_UPDATE_REPO: &str = "losearchcode/prism-browser-pro";

/// Read-only upstream release API used solely to notify operators when upstream
/// Fury publishes source changes they may want to review and port.
const UPSTREAM_FURY_RELEASES: &str =
    "https://api.github.com/repos/furyteamtop/fury-antidetect-browser/releases?per_page=3";

#[derive(Serialize)]
pub struct UpdateCheck {
    pub current: &'static str,
    pub latest: Option<String>,
    pub url: Option<String>,
    pub download: Option<String>,
    pub notes: Option<String>,
    /// `"current" | "available" | "unconfigured" | "unpublished" | "unreachable"`
    pub status: &'static str,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateSourceConfig {
    pub repo: String,
    pub manifest_url: String,
    pub pubkey: String,
    pub effective_feed: Option<String>,
    pub upstream_baseline: &'static str,
}

#[derive(Serialize)]
pub struct UpstreamFuryCheck {
    pub baseline: &'static str,
    pub latest: Option<String>,
    pub has_newer: bool,
    pub url: Option<String>,
    pub notes: Option<String>,
    /// `"current" | "available" | "unpublished" | "unreachable"`
    pub status: &'static str,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PortableAsset {
    pub url: String,
    pub sha256: Option<String>,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PortableManifest {
    pub version: String,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub platforms: BTreeMap<String, PortableAsset>,
}

#[derive(Clone, Default, Serialize)]
pub struct InstallProgress {
    /// `"idle" | "checking" | "downloading" | "stopping" | "installing" | "restarting" | "failed"`
    pub stage: &'static str,
    pub received: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
}

static PROGRESS: Mutex<InstallProgress> =
    Mutex::new(InstallProgress { stage: "idle", received: 0, total: None, error: None });

static INSTALLING: AtomicBool = AtomicBool::new(false);

pub fn installing() -> bool {
    INSTALLING.load(Ordering::SeqCst)
}

fn set_stage(stage: &'static str) {
    if let Ok(mut p) = PROGRESS.lock() {
        p.stage = stage;
    }
}

pub fn current_version() -> &'static str {
    match option_env!("PRISM_APP_VERSION") {
        Some(v) => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                env!("CARGO_PKG_VERSION")
            } else {
                trimmed
            }
        }
        None => env!("CARGO_PKG_VERSION"),
    }
}

fn current() -> &'static str {
    current_version()
}

fn platform_key() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "darwin-aarch64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "darwin-x86_64"
    } else {
        "linux-x86_64"
    }
}

/// Parses an optional `-pro.<n>` build suffix from a version string.
fn parse_pro_rev(ver: &str) -> Option<u64> {
    let trimmed = ver.trim().trim_start_matches(['v', 'V']);
    let without_meta = trimmed.split('+').next().unwrap_or("");
    let (_, pre) = without_meta.split_once('-')?;
    let rest = pre.strip_prefix("pro.")?;
    rest.split('.').next()?.parse::<u64>().ok()
}

/// Compare two dotted versions numerically, treating `-pro.<n>` as newer than
/// the plain upstream base version while keeping standard `-rc`/`-beta`
/// pre-releases older than their own final release.
fn newer(latest: &str, current: &str) -> bool {
    let base_parts = |v: &str| -> Vec<u64> {
        v.trim()
            .trim_start_matches(['v', 'V'])
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (base_parts(latest), base_parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }

    let has_pre = |v: &str| -> bool {
        v.trim()
            .trim_start_matches(['v', 'V'])
            .split('+')
            .next()
            .unwrap_or("")
            .contains('-')
    };
    match (parse_pro_rev(latest), parse_pro_rev(current)) {
        (Some(na), Some(nb)) => na > nb,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => !has_pre(latest) && has_pre(current),
    }
}

fn validate_repo_slug(raw: &str) -> Result<String, String> {
    let s = raw.trim().trim_matches('/');
    if s.is_empty() {
        return Ok(String::new());
    }
    if s.contains("://") || s.contains("..") || s.chars().any(char::is_whitespace) {
        return Err("仓库名格式应为 owner/repo（例如 myname/prism-browser-pro）".into());
    }
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err("仓库名格式应为 owner/repo（例如 myname/prism-browser-pro）".into());
    }
    Ok(format!("{}/{}", parts[0], parts[1]))
}

fn is_allowed_feed_url(u: &str) -> bool {
    if u.starts_with("https://") {
        return true;
    }
    u.starts_with("http://127.0.0.1:")
        || u.starts_with("http://127.0.0.1/")
        || u.starts_with("http://localhost:")
        || u.starts_with("http://localhost/")
}

fn parse_minisign_pubkey(raw: &str) -> Result<minisign_verify::PublicKey, String> {
    let trimmed = raw.trim();
    if trimmed.contains('\n') {
        minisign_verify::PublicKey::decode(trimmed)
            .map_err(|e| format!("minisign 公钥无效: {e}"))
    } else if let Ok(pk) = minisign_verify::PublicKey::from_base64(trimmed) {
        Ok(pk)
    } else {
        // Also accept base64-encoded two-line minisign pubkey blocks like Tauri's pubkey format.
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(trimmed)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or_else(|| "minisign 公钥格式无效".to_string())?;
        minisign_verify::PublicKey::decode(&decoded)
            .map_err(|e| format!("minisign 公钥无效: {e}"))
    }
}

fn resolve_source_config(state: &crate::commands::AppState) -> UpdateSourceConfig {
    let s = state.settings.lock().unwrap();
    let repo = s
        .update_repo
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            option_env!("PRISM_UPDATE_REPO")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| DEFAULT_UPDATE_REPO.to_string());
    let manifest_url = s
        .update_manifest_url
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_default();
    let pubkey = s
        .update_pubkey
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            option_env!("PRISM_UPDATER_PUBKEY")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_default();
    drop(s);

    let effective_feed = std::env::var("PRISM_UPDATE_FEED")
        .or_else(|_| std::env::var("FURY_UPDATE_FEED"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| (!manifest_url.is_empty()).then(|| manifest_url.clone()))
        .or_else(|| {
            (!repo.is_empty()).then(|| {
                format!("https://github.com/{repo}/releases/latest/download/latest-portable.json")
            })
        });

    UpdateSourceConfig {
        repo,
        manifest_url,
        pubkey,
        effective_feed,
        upstream_baseline: UPSTREAM_FURY_BASELINE,
    }
}

#[tauri::command]
pub fn get_update_source(state: tauri::State<'_, crate::commands::AppState>) -> UpdateSourceConfig {
    resolve_source_config(&state)
}

#[tauri::command]
pub fn set_update_source(
    state: tauri::State<'_, crate::commands::AppState>,
    repo: String,
    manifest_url: String,
    pubkey: String,
) -> Result<UpdateSourceConfig, crate::commands::ApiErr> {
    let clean_repo =
        validate_repo_slug(&repo).map_err(crate::commands::ApiErr::local)?;
    let clean_manifest = manifest_url.trim().to_string();
    if !clean_manifest.is_empty() && !is_allowed_feed_url(&clean_manifest) {
        return Err(crate::commands::ApiErr::local(
            "自定义清单 URL 必须以 https:// 开头（或本地回环 http://127.0.0.1）",
        ));
    }
    let clean_pubkey = pubkey.trim().to_string();
    if !clean_pubkey.is_empty() {
        let _ = parse_minisign_pubkey(&clean_pubkey)
            .map_err(crate::commands::ApiErr::local)?;
    }

    {
        let mut s = state.settings.lock().unwrap();
        s.update_repo = (!clean_repo.is_empty()).then_some(clean_repo);
        s.update_manifest_url = (!clean_manifest.is_empty()).then_some(clean_manifest);
        s.update_pubkey = (!clean_pubkey.is_empty()).then_some(clean_pubkey);
        s.save(&state.config_dir)
            .map_err(|e| crate::commands::ApiErr::local(e.to_string()))?;
    }

    Ok(resolve_source_config(&state))
}

async fn fetch_portable_manifest(
    http: &reqwest::Client,
    feed_url: &str,
) -> Result<PortableManifest, String> {
    let res = http
        .get(feed_url)
        .header("User-Agent", format!("PrismBrowserPro/{}", current()))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("无法连接更新源: {e}"))?;

    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("UNPUBLISHED".to_string());
    }
    if !res.status().is_success() {
        return Err(format!("更新源返回 HTTP {}", res.status()));
    }
    res.json::<PortableManifest>()
        .await
        .map_err(|e| format!("更新清单解析失败: {e}"))
}

#[tauri::command]
pub async fn check_update(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<UpdateCheck, crate::commands::ApiErr> {
    let src = resolve_source_config(&state);
    let Some(feed_url) = src.effective_feed else {
        return Ok(UpdateCheck {
            current: current(),
            latest: None,
            url: None,
            download: None,
            notes: None,
            status: "unconfigured",
            message: None,
        });
    };

    let http = state.http().await?;
    let manifest = match fetch_portable_manifest(&http, &feed_url).await {
        Ok(m) => m,
        Err(msg) if msg == "UNPUBLISHED" => {
            return Ok(UpdateCheck {
                current: current(),
                latest: None,
                url: None,
                download: None,
                notes: None,
                status: "unpublished",
                message: None,
            });
        }
        Err(msg) => {
            return Ok(UpdateCheck {
                current: current(),
                latest: None,
                url: None,
                download: None,
                notes: None,
                status: "unreachable",
                message: Some(msg),
            });
        }
    };

    let asset = manifest.platforms.get(platform_key());
    let has_update = newer(&manifest.version, current());

    Ok(UpdateCheck {
        current: current(),
        latest: Some(manifest.version),
        url: manifest.release_url,
        download: asset.map(|a| a.url.clone()),
        notes: manifest.notes,
        status: if has_update { "available" } else { "current" },
        message: None,
    })
}

/// Read-only check against upstream `furyteamtop/fury-antidetect-browser` so the
/// operator can see when upstream source releases ship without ever triggering a
/// binary overwrite.
#[tauri::command]
pub async fn check_upstream_fury(
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<UpstreamFuryCheck, crate::commands::ApiErr> {
    let unreachable = |message: String| UpstreamFuryCheck {
        baseline: UPSTREAM_FURY_BASELINE,
        latest: None,
        has_newer: false,
        url: None,
        notes: None,
        status: "unreachable",
        message: Some(message),
    };

    let res = state
        .http().await?
        .get(UPSTREAM_FURY_RELEASES)
        .header("User-Agent", format!("PrismBrowserPro/{}", current()))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await;

    let res = match res {
        Ok(r) => r,
        Err(e) => return Ok(unreachable(format!("无法连接上游仓库: {e}"))),
    };
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpstreamFuryCheck {
            baseline: UPSTREAM_FURY_BASELINE,
            latest: None,
            has_newer: false,
            url: None,
            notes: None,
            status: "unpublished",
            message: None,
        });
    }
    if !res.status().is_success() {
        return Ok(unreachable(format!("上游返回 HTTP {}", res.status())));
    }

    let body: serde_json::Value = match res.json().await {
        Ok(v) => v,
        Err(e) => return Ok(unreachable(format!("上游响应解析失败: {e}"))),
    };
    let Some(newest) = body.as_array().and_then(|a| a.first()) else {
        return Ok(UpstreamFuryCheck {
            baseline: UPSTREAM_FURY_BASELINE,
            latest: None,
            has_newer: false,
            url: None,
            notes: None,
            status: "unpublished",
            message: None,
        });
    };

    let latest = newest
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let has_newer = !latest.is_empty() && newer(latest, UPSTREAM_FURY_BASELINE);

    Ok(UpstreamFuryCheck {
        baseline: UPSTREAM_FURY_BASELINE,
        latest: (!latest.is_empty()).then(|| latest.to_string()),
        has_newer,
        url: newest.get("html_url").and_then(|v| v.as_str()).map(str::to_string),
        notes: newest.get("body").and_then(|v| v.as_str()).map(str::to_string),
        status: if has_newer { "available" } else { "current" },
        message: None,
    })
}

#[tauri::command]
pub async fn open_url(url: String) -> Result<(), crate::commands::ApiErr> {
    if !url.starts_with("https://") && !url.starts_with("mailto:") {
        return Err(crate::commands::ApiErr::local(format!(
            "refusing to open {url}: only https and mailto links"
        )));
    }

    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open").arg(&url).spawn();

    #[cfg(windows)]
    let spawned = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open").arg(&url).spawn();

    spawned
        .map(|_| ())
        .map_err(|e| crate::commands::ApiErr::local(format!("could not open a browser: {e}")))
}

#[tauri::command]
pub fn update_progress() -> InstallProgress {
    PROGRESS.lock().map(|p| p.clone()).unwrap_or_default()
}

fn coded(code: &str, message: impl Into<String>) -> crate::commands::ApiErr {
    let mut e = crate::commands::ApiErr::local(message);
    e.code = Some(code.to_string());
    e
}

/// Verifies checksum + optional minisign signature of a portable `.zip`, safely
/// extracts its entries into `extract_dir` (blocking path traversal), and returns
/// the directory containing `fury-desktop.exe`.
pub fn verify_and_extract_portable_zip(
    zip_bytes: &[u8],
    expected_sha256: Option<&str>,
    signature: Option<&str>,
    pubkey: Option<&str>,
    extract_dir: &Path,
) -> Result<PathBuf, String> {
    let actual_sha = hex::encode(Sha256::digest(zip_bytes));
    if let Some(exp) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
        if !actual_sha.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "便携更新包 SHA-256 校验失败（期望 {exp}，实际 {actual_sha}）"
            ));
        }
    }

    if let Some(pk_raw) = pubkey.map(str::trim).filter(|s| !s.is_empty()) {
        let sig_raw = signature
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "已配置 minisign 公钥，但更新清单未提供签名".to_string())?;
        let pk = parse_minisign_pubkey(pk_raw)?;
        let sig = minisign_verify::Signature::decode(sig_raw)
            .map_err(|e| format!("更新包签名格式无效: {e}"))?;
        pk.verify(zip_bytes, &sig, false)
            .map_err(|e| format!("更新包 minisign 验签失败，已拒绝替换: {e}"))?;
    }

    if extract_dir.exists() {
        let _ = std::fs::remove_dir_all(extract_dir);
    }
    std::fs::create_dir_all(extract_dir).map_err(|e| format!("创建解压目录失败: {e}"))?;

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| format!("读取便携更新 zip 失败: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 zip 条目失败: {e}"))?;
        let Some(rel_path) = entry.enclosed_name() else {
            return Err(format!(
                "更新包包含不安全路径条目: {}",
                entry.name().unwrap_or_default()
            ));
        };
        let dest = extract_dir.join(rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| format!("创建目录失败: {e}"))?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out =
                std::fs::File::create(&dest).map_err(|e| format!("写入文件失败: {e}"))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("解压文件失败: {e}"))?;
        }
    }

    resolve_extracted_payload_dir(extract_dir)
}

fn resolve_extracted_payload_dir(extract_dir: &Path) -> Result<PathBuf, String> {
    let exe_name = if cfg!(windows) { "fury-desktop.exe" } else { "fury-desktop" };
    if extract_dir.join(exe_name).is_file() {
        return Ok(extract_dir.to_path_buf());
    }
    let dirs: Vec<PathBuf> = std::fs::read_dir(extract_dir)
        .map_err(|e| format!("扫描解压目录失败: {e}"))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_dir())
        .collect();
    if dirs.len() == 1 && dirs[0].join(exe_name).is_file() {
        return Ok(dirs[0].clone());
    }
    Err(format!("便携更新包内未找到可执行主程序 ({exe_name})"))
}

async fn ensure_no_running_profiles() -> Result<(), crate::commands::ApiErr> {
    if let Ok(status) = crate::agent::call::<serde_json::Value>("status", serde_json::json!({})).await {
        let open = status["running"].as_array().map_or(0, Vec::len);
        if open > 0 {
            return Err(coded(
                "profiles_open",
                format!("{open} profile(s) are open; close them first"),
            ));
        }
    }
    Ok(())
}

async fn shutdown_agent_and_swap_portable(
    app: &tauri::AppHandle,
    install_dir: &Path,
    payload_dir: &Path,
    staging_dir: &Path,
) -> Result<(), crate::commands::ApiErr> {
    set_stage("stopping");
    INSTALLING.store(true, Ordering::SeqCst);
    match crate::agent::call::<serde_json::Value>("agent.shutdown", serde_json::json!({})).await {
        Ok(_) => {
            for _ in 0..40 {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                if fury_platform::Stream::connect(&crate::agent::ipc_endpoint()).await.is_err() {
                    break;
                }
            }
        }
        Err(e) => eprintln!("agent did not stop before portable swap: {e}"),
    }

    set_stage("installing");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let script_path = staging_dir.join("apply-update.ps1");
        let backup_dir = staging_dir.join("backup");
        let ps_script = r#"param(
  [int]$WaitPid,
  [string]$InstallDir,
  [string]$PayloadDir,
  [string]$StagingDir,
  [string]$BackupDir
)
$ErrorActionPreference = 'Stop'
for ($i = 0; $i -lt 120; $i++) {
  if (-not (Get-Process -Id $WaitPid -ErrorAction SilentlyContinue)) { break }
  Start-Sleep -Milliseconds 250
}
foreach ($procName in @('fury-agent', 'mz-net-gateway')) {
  Get-Process -Name $procName -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
  } | Stop-Process -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Milliseconds 400
New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
$backed = @()
Get-ChildItem -Path $PayloadDir -File -Recurse | ForEach-Object {
  $rel = $_.FullName.Substring($PayloadDir.Length).TrimStart('\', '/')
  $dst = Join-Path $InstallDir $rel
  if (Test-Path $dst) {
    $bak = Join-Path $BackupDir $rel
    New-Item -ItemType Directory -Force -Path (Split-Path $bak -Parent) | Out-Null
    Copy-Item -Force $dst $bak
    $backed += [PSCustomObject]@{ Dst = $dst; Bak = $bak }
  }
}
try {
  Copy-Item -Path (Join-Path $PayloadDir '*') -Destination $InstallDir -Recurse -Force
} catch {
  foreach ($item in $backed) {
    Copy-Item -Force $item.Bak $item.Dst -ErrorAction SilentlyContinue
  }
  $exe = Join-Path $InstallDir 'fury-desktop.exe'
  if (Test-Path $exe) { Start-Process -FilePath $exe -WorkingDirectory $InstallDir }
  exit 1
}
$newExe = Join-Path $InstallDir 'fury-desktop.exe'
if (Test-Path $newExe) {
  Start-Process -FilePath $newExe -WorkingDirectory $InstallDir
}
Start-Sleep -Milliseconds 300
Remove-Item -Path $StagingDir -Recurse -Force -ErrorAction SilentlyContinue
"#;
        if let Err(e) = std::fs::write(&script_path, ps_script) {
            INSTALLING.store(false, Ordering::SeqCst);
            let _ = crate::agent::ensure_running().await;
            return Err(coded("update_failed", format!("写入原地更新脚本失败: {e}")));
        }

        let pid_str = std::process::id().to_string();
        if let Err(e) = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
                "-WaitPid",
                &pid_str,
                "-InstallDir",
                &install_dir.to_string_lossy(),
                "-PayloadDir",
                &payload_dir.to_string_lossy(),
                "-StagingDir",
                &staging_dir.to_string_lossy(),
                "-BackupDir",
                &backup_dir.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            INSTALLING.store(false, Ordering::SeqCst);
            let _ = crate::agent::ensure_running().await;
            return Err(coded("update_failed", format!("启动原地更新器失败: {e}")));
        }

        set_stage("restarting");
        app.exit(0);
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let _ = (app, install_dir, payload_dir, staging_dir);
        INSTALLING.store(false, Ordering::SeqCst);
        Err(coded("update_failed", "非 Windows 平台暂不支持绿色压缩包原地自更新"))
    }
}

#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::commands::AppState>,
) -> Result<(), crate::commands::ApiErr> {
    let res = install_from_feed(&app, &state).await;
    if let Err(e) = &res {
        if let Ok(mut p) = PROGRESS.lock() {
            p.stage = "failed";
            p.error = Some(e.message.clone());
        }
    }
    res
}

async fn install_from_feed(
    app: &tauri::AppHandle,
    state: &crate::commands::AppState,
) -> Result<(), crate::commands::ApiErr> {
    if let Ok(mut p) = PROGRESS.lock() {
        *p = InstallProgress { stage: "checking", ..Default::default() };
    }
    ensure_no_running_profiles().await?;

    let src = resolve_source_config(state);
    let feed_url = src
        .effective_feed
        .ok_or_else(|| coded("update_failed", "请先在「设置 → 关于」中配置自己的更新仓库或清单 URL"))?;

    let http = state.http().await?;
    let manifest = fetch_portable_manifest(&http, &feed_url)
        .await
        .map_err(|e| coded("update_failed", e))?;

    if !newer(&manifest.version, current()) {
        return Err(coded("update_failed", "当前已是最新版本，无需重复更新"));
    }

    let asset = manifest
        .platforms
        .get(platform_key())
        .ok_or_else(|| coded("update_failed", format!("更新清单未包含平台 {} 的便携包", platform_key())))?;
    if !is_allowed_feed_url(&asset.url) {
        return Err(coded("update_failed", "更新包下载地址必须为 https://"));
    }
    let expected_sha = asset
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| coded("update_failed", "更新清单缺少必填 sha256 校验值"))?;

    set_stage("downloading");
    let mut resp = http
        .get(&asset.url)
        .header("User-Agent", format!("PrismBrowserPro/{}", current()))
        .send()
        .await
        .map_err(|e| coded("update_failed", format!("下载更新包失败: {e}")))?;
    if !resp.status().is_success() {
        return Err(coded("update_failed", format!("下载更新包返回 HTTP {}", resp.status())));
    }
    if let Ok(mut p) = PROGRESS.lock() {
        p.total = resp.content_length();
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| coded("update_failed", format!("读取更新包数据失败: {e}")))?
    {
        bytes.extend_from_slice(&chunk);
        if let Ok(mut p) = PROGRESS.lock() {
            p.received = bytes.len() as u64;
        }
    }

    let exe_path = std::env::current_exe()
        .map_err(|e| coded("update_failed", format!("获取当前程序路径失败: {e}")))?;
    let install_dir = exe_path
        .parent()
        .ok_or_else(|| coded("update_failed", "无法确定当前程序目录"))?
        .to_path_buf();
    let staging_dir = install_dir.join("_update_staging");
    let extract_dir = staging_dir.join("extracted");

    let pubkey_opt = (!src.pubkey.is_empty()).then_some(src.pubkey.as_str());
    let payload_dir = verify_and_extract_portable_zip(
        &bytes,
        Some(expected_sha),
        asset.signature.as_deref(),
        pubkey_opt,
        &extract_dir,
    )
    .map_err(|e| coded("update_failed", e))?;

    shutdown_agent_and_swap_portable(app, &install_dir, &payload_dir, &staging_dir).await
}

#[tauri::command]
pub async fn install_portable_zip(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::commands::AppState>,
    zip_path: String,
) -> Result<(), crate::commands::ApiErr> {
    let res = install_from_local_zip(&app, &state, &zip_path).await;
    if let Err(e) = &res {
        if let Ok(mut p) = PROGRESS.lock() {
            p.stage = "failed";
            p.error = Some(e.message.clone());
        }
    }
    res
}

async fn install_from_local_zip(
    app: &tauri::AppHandle,
    state: &crate::commands::AppState,
    zip_path: &str,
) -> Result<(), crate::commands::ApiErr> {
    if let Ok(mut p) = PROGRESS.lock() {
        *p = InstallProgress { stage: "checking", ..Default::default() };
    }
    ensure_no_running_profiles().await?;

    let path = PathBuf::from(zip_path.trim().trim_matches('"'));
    if !path.is_file() {
        return Err(coded("update_failed", format!("未找到本地更新包: {}", path.display())));
    }
    let bytes = std::fs::read(&path)
        .map_err(|e| coded("update_failed", format!("读取本地更新包失败: {e}")))?;

    // Optional sidecar .sha256 / .minisig files beside the local zip.
    let sidecar_sha = std::fs::read_to_string(format!("{}.sha256", path.display()))
        .ok()
        .and_then(|s| s.split_whitespace().next().map(ToString::to_string));
    let sidecar_sig = std::fs::read_to_string(format!("{}.minisig", path.display())).ok();
    let src = resolve_source_config(state);
    let pubkey_opt = if sidecar_sig.is_some() && !src.pubkey.is_empty() {
        Some(src.pubkey.as_str())
    } else {
        None
    };

    let exe_path = std::env::current_exe()
        .map_err(|e| coded("update_failed", format!("获取当前程序路径失败: {e}")))?;
    let install_dir = exe_path
        .parent()
        .ok_or_else(|| coded("update_failed", "无法确定当前程序目录"))?
        .to_path_buf();
    let staging_dir = install_dir.join("_update_staging");
    let extract_dir = staging_dir.join("extracted");

    let payload_dir = verify_and_extract_portable_zip(
        &bytes,
        sidecar_sha.as_deref(),
        sidecar_sig.as_deref(),
        pubkey_opt,
        &extract_dir,
    )
    .map_err(|e| coded("update_failed", e))?;

    shutdown_agent_and_swap_portable(app, &install_dir, &payload_dir, &staging_dir).await
}

pub fn maybe_install_on_start(_app: &tauri::AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf
    }

    #[test]
    fn versions_compare_as_numbers_not_as_text() {
        assert!(newer("0.10.0", "0.9.0"));
        assert!(!newer("0.9.0", "0.10.0"));
    }

    #[test]
    fn the_same_version_is_not_an_update() {
        assert!(!newer("1.2.3", "1.2.3"));
        assert!(!newer("v1.2.3", "1.2.3"), "a v prefix is not a new version");
    }

    #[test]
    fn shorter_versions_still_compare() {
        assert!(newer("1.1", "1.0.9"));
        assert!(!newer("1.0", "1.0.0"));
    }

    #[test]
    fn a_release_candidate_does_not_beat_its_own_release() {
        assert!(!newer("1.2.0-rc.1", "1.2.0"));
        assert!(newer("1.2.0-rc.1", "1.1.9"));
        assert!(newer("1.2.0", "1.2.0-rc.1"));
    }

    #[test]
    fn nonsense_does_not_announce_an_update() {
        assert!(!newer("banana", "0.0.1"));
    }

    #[test]
    fn pro_version_comparison_orders_pro_revisions_above_base() {
        assert!(newer("0.7.5-pro.1", "0.7.5"));
        assert!(newer("0.7.5-pro.2", "0.7.5-pro.1"));
        assert!(!newer("0.7.5-pro.1", "0.7.5-pro.2"));
        assert!(!newer("0.7.5", "0.7.5-pro.1"));
        assert!(newer("0.7.6", "0.7.5-pro.9"));
    }

    #[test]
    fn four_part_version_comparison_tracks_upstream_plus_local_revision() {
        assert!(newer("0.7.5.1", "0.7.5"));
        assert!(newer("0.7.5.2", "0.7.5.1"));
        assert!(newer("0.7.5.10", "0.7.5.2"));
        assert!(newer("0.7.6.1", "0.7.5.99"));
        assert!(!newer("v0.7.5.1", "0.7.5.1"));
        assert!(!newer("0.7.5", "0.7.5.1"));
    }

    #[test]
    fn portable_zip_verify_and_extract_validates_sha256_and_blocks_zip_slip() {
        let dir = std::env::temp_dir().join(format!("prism-upd-test-{}", uuid::Uuid::now_v7()));
        let exe_name = if cfg!(windows) { "fury-desktop.exe" } else { "fury-desktop" };
        let nested_name = format!("prism/{exe_name}");
        let valid_zip = build_test_zip(&[
            (&nested_name, b"MZ-PAYLOAD"),
            ("prism/fury-agent.exe", b"AGENT"),
        ]);
        let sha = hex::encode(Sha256::digest(&valid_zip));

        let payload =
            verify_and_extract_portable_zip(&valid_zip, Some(&sha), None, None, &dir).unwrap();
        assert!(payload.join(exe_name).is_file());
        let mut extracted_bytes = Vec::new();
        std::fs::File::open(payload.join(exe_name))
            .unwrap()
            .read_to_end(&mut extracted_bytes)
            .unwrap();
        assert_eq!(extracted_bytes, b"MZ-PAYLOAD");

        // Wrong SHA-256 must fail cleanly.
        let bad_sha = "0".repeat(64);
        let err_sha =
            verify_and_extract_portable_zip(&valid_zip, Some(&bad_sha), None, None, &dir)
                .unwrap_err();
        assert!(err_sha.contains("SHA-256"), "{err_sha}");

        // Missing desktop binary must fail.
        let missing_exe_zip = build_test_zip(&[("readme.txt", b"hello")]);
        let err_missing =
            verify_and_extract_portable_zip(&missing_exe_zip, None, None, None, &dir).unwrap_err();
        assert!(err_missing.contains(exe_name), "{err_missing}");

        // Zip-Slip path traversal must be refused.
        let slip_zip = build_test_zip(&[("../evil.exe", b"bad")]);
        let err_slip =
            verify_and_extract_portable_zip(&slip_zip, None, None, None, &dir).unwrap_err();
        assert!(err_slip.contains("不安全路径"), "{err_slip}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn portable_minisign_verification_rejects_missing_or_invalid_signature() {
        let dir = std::env::temp_dir().join(format!("prism-sig-test-{}", uuid::Uuid::now_v7()));
        let exe_name = if cfg!(windows) { "fury-desktop.exe" } else { "fury-desktop" };
        let valid_zip = build_test_zip(&[(exe_name, b"MZ")]);
        let pubkey = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

        let err_no_sig =
            verify_and_extract_portable_zip(&valid_zip, None, None, Some(pubkey), &dir)
                .unwrap_err();
        assert!(err_no_sig.contains("签名"), "{err_no_sig}");

        let err_bad_sig = verify_and_extract_portable_zip(
            &valid_zip,
            None,
            Some("not-a-valid-signature"),
            Some(pubkey),
            &dir,
        )
        .unwrap_err();
        assert!(err_bad_sig.contains("签名"), "{err_bad_sig}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
