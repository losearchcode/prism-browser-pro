// SPDX-License-Identifier: AGPL-3.0-or-later

//! Multi-kernel catalog, downloader, SHA-256 verifier, integrity manifest, and launcher resolver.
//!
//! Supports dual browser engines side by side:
//! - Fury Chromium builds (v0.7.3 Chrome 158, v0.6.9 Chrome 157)
//! - Camoufox Firefox builds (159, 158, 156, 152)

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

pub const DEFAULT_KERNEL_ID: &str = "fury-chromium-158";
pub const INTEGRITY_MANIFEST_FILE: &str = ".prism-kernel-integrity.json";
const INTEGRITY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KernelEngine {
    Chromium,
    Gecko,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sha256Target {
    Archive,
    XulDll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KernelIntegrityStatus {
    NotInstalled,
    Verified,
    MigrationRequired,
    Corrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KernelIntegrityManifest {
    pub schema_version: u32,
    pub kernel_id: String,
    pub version: String,
    pub archive_sha256: String,
    pub entry_rel_path: String,
    pub files: BTreeMap<String, String>,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct KernelVerification {
    pub status: KernelIntegrityStatus,
    pub binary_path: Option<PathBuf>,
    pub message: Option<String>,
    pub repair_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct KernelCatalogItem {
    pub id: String,
    pub engine: KernelEngine,
    pub name: String,
    pub version: String,
    pub major_version: u32,
    pub description: String,
    pub download_url: String,
    pub archive_format: String, // "tar.xz" | "zip"
    pub file_size: u64,
    pub expected_sha256: String,
    pub expected_xul_sha256: Option<String>,
    pub sha256_target: Sha256Target,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct KernelInfo {
    pub id: String,
    pub engine: KernelEngine,
    pub name: String,
    pub version: String,
    pub major_version: u32,
    pub description: String,
    pub download_url: String,
    pub archive_format: String,
    pub file_size: u64,
    pub expected_sha256: String,
    pub is_default: bool,
    pub installed: bool,
    pub integrity_status: KernelIntegrityStatus,
    pub integrity_message: Option<String>,
    pub repair_hint: Option<String>,
    pub binary_path: Option<String>,
    pub storage_dir: String,
    pub profile_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KernelDownloadProgress {
    pub kernel_id: String,
    pub status: String, // "idle" | "downloading" | "extracting" | "verifying" | "installed" | "error"
    pub downloaded: u64,
    pub total: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedKernel {
    pub id: String,
    pub engine: KernelEngine,
    pub major_version: u32,
    pub version: String,
    pub binary_path: PathBuf,
}

pub fn catalogue() -> Vec<KernelCatalogItem> {
    vec![
        KernelCatalogItem {
            id: "fury-chromium-158".into(),
            engine: KernelEngine::Chromium,
            name: "Chrome 158 (Fury v0.7.3)".into(),
            version: "158.0.8127.89".into(),
            major_version: 158,
            description: "Fury 原生 C++ 反检测 Chromium 158 内核（含 Canvas/WebGL/Audio/WebRTC/Widevine 全套硬件伪装）".into(),
            download_url: "https://github.com/furyteamtop/fury-antidetect-browser/releases/download/v0.7.3/fury-core-0.7.3-windows-x64.tar.xz".into(),
            archive_format: "tar.xz".into(),
            file_size: 154_432_780,
            expected_sha256: "8b47a53e413d15f63787852216ca0fa14ca46197ea12100ecdadb09dac27b8a6".into(),
            expected_xul_sha256: None,
            sha256_target: Sha256Target::Archive,
            is_default: true,
        },
        KernelCatalogItem {
            id: "fury-chromium-157".into(),
            engine: KernelEngine::Chromium,
            name: "Chrome 157 (Fury v0.6.9)".into(),
            version: "157.0.8103.39".into(),
            major_version: 157,
            description: "Fury Chromium 157 LTS 版本内核（适用于需要 157 UA 与 Pointer/Touch 对抗基线的账号）".into(),
            download_url: "https://github.com/furyteamtop/fury-antidetect-browser/releases/download/v0.6.9/fury-core-0.6.9-windows-x64.tar.xz".into(),
            archive_format: "tar.xz".into(),
            file_size: 150_535_196,
            expected_sha256: "78a689c4fb300f39859cb6857f30c28b8f74a77bbfab26e59cba4987013ffde2".into(),
            expected_xul_sha256: None,
            sha256_target: Sha256Target::Archive,
            is_default: false,
        },
        KernelCatalogItem {
            id: "camoufox-159".into(),
            engine: KernelEngine::Gecko,
            name: "Firefox 159 (Camoufox Beta.43)".into(),
            version: "159.0".into(),
            major_version: 159,
            description: "Camoufox 最新 Firefox 159 Gecko 引擎，独立 TLS/HTTP2 与 C++ 级 DOM 指纹对抗".into(),
            download_url: "https://github.com/daijro/camoufox/releases/download/v159.0-beta.43/camoufox-159.0-beta.43-win.x86_64.zip".into(),
            archive_format: "zip".into(),
            file_size: 1_327_924_520,
            expected_sha256: "e9bba4a1057dec1ecb84c40d860529b67ecd18a70a3ad47ad4055522f3b092b4".into(),
            expected_xul_sha256: Some("7718fc7faf5be29c26c9fc35982ed73cecf91ec8cc09872ce4abea153beded67".into()),
            sha256_target: Sha256Target::Archive,
            is_default: false,
        },
        KernelCatalogItem {
            id: "camoufox-158".into(),
            engine: KernelEngine::Gecko,
            name: "Firefox 158 (Camoufox Beta.41 精简版)".into(),
            version: "158.0.1".into(),
            major_version: 158,
            description: "Camoufox 158 精简版（仅保留 Windows 字体库，体积更小、下载更快）".into(),
            download_url: "https://github.com/mouzhai163/browser-kernel/releases/download/firefox-v158.0.1-beta.41-mz1/mz-browser-kernel-firefox-158.0.1-beta.41-win-x64.zip".into(),
            archive_format: "zip".into(),
            file_size: 623_017_839,
            expected_sha256: "24735df5ee2949ffd1f890cf412904ed01efc7c6d54e9d8bd1c8e5a7b410303c".into(),
            expected_xul_sha256: Some("9300d7aedd09855626c64baa6daaa5d574ffb310dd044b91e2ca2800a75d8648".into()),
            sha256_target: Sha256Target::Archive,
            is_default: false,
        },
        KernelCatalogItem {
            id: "camoufox-156".into(),
            engine: KernelEngine::Gecko,
            name: "Firefox 156 (Camoufox Beta.39)".into(),
            version: "156.0.1".into(),
            major_version: 156,
            description: "Camoufox 156 稳定版 Gecko 引擎".into(),
            download_url: "https://github.com/daijro/camoufox/releases/download/v156.0.1-beta.39/camoufox-156.0.1-beta.39-win.x86_64.zip".into(),
            archive_format: "zip".into(),
            file_size: 1_311_805_112,
            expected_sha256: "b38343bc3b596c16070d584c9344650011be6a8704443121f185cd8e55843177".into(),
            expected_xul_sha256: Some("cf24ecefef436dd801e875b335883f677b5c1a56a3f38a6a1faf582cebf136f6".into()),
            sha256_target: Sha256Target::Archive,
            is_default: false,
        },
        KernelCatalogItem {
            id: "camoufox-152".into(),
            engine: KernelEngine::Gecko,
            name: "Firefox 152 (Camoufox Beta.30)".into(),
            version: "152.0.4".into(),
            major_version: 152,
            description: "Camoufox 152 轻量经典版 Gecko 引擎（~470 MB，适合老站兼容）".into(),
            download_url: "https://github.com/daijro/camoufox/releases/download/v152.0.4-beta.30/camoufox-152.0.4-beta.30-win.x86_64.zip".into(),
            archive_format: "zip".into(),
            file_size: 493_141_328,
            expected_sha256: "ea52a02fb1cfb1813ef6a326bea03fb2b650c9774143d953a94a27bfc8f10072".into(),
            expected_xul_sha256: Some("a4ff74c368bc785f91ceeffef7968528e1f04187fc90e780df13833dba6af136".into()),
            sha256_target: Sha256Target::Archive,
            is_default: false,
        },
    ]
}

pub fn find_catalog(kernel_id: &str) -> Option<KernelCatalogItem> {
    let trimmed = kernel_id.trim();
    catalogue().into_iter().find(|k| k.id == trimmed)
}

pub fn kernel_install_dir(kernel_id: &str) -> PathBuf {
    crate::paths::kernels_dir().join(kernel_id)
}

fn candidate_binary_names(engine: KernelEngine) -> &'static [&'static str] {
    match engine {
        KernelEngine::Chromium => {
            if cfg!(windows) {
                &["Fury.exe", "chrome.exe"]
            } else {
                &["Fury", "Chromium", "chrome"]
            }
        }
        KernelEngine::Gecko => {
            if cfg!(windows) {
                &["camoufox.exe", "firefox.exe"]
            } else {
                &["camoufox", "camoufox-bin", "firefox"]
            }
        }
    }
}

fn find_binary_in_dir(dir: &Path, engine: KernelEngine) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if crate::paths::is_reparse_or_symlink(&meta) {
            return None;
        }
    }
    let names = candidate_binary_names(engine);

    for name in names {
        let p = dir.join(name);
        if let Ok(meta) = std::fs::symlink_metadata(&p) {
            if !crate::paths::is_reparse_or_symlink(&meta) && meta.is_file() {
                return Some(p);
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let meta = std::fs::symlink_metadata(&p).ok()?;
                if !crate::paths::is_reparse_or_symlink(&meta) && meta.is_dir() {
                    Some(p)
                } else {
                    None
                }
            })
            .collect();
        subdirs.sort();
        for p in subdirs {
            if let Some(found) = find_binary_in_dir(&p, engine) {
                return Some(found);
            }
        }
    }
    None
}

fn normalize_rel_path(rel: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(p) => {
                let s = p.to_str().ok_or_else(|| anyhow::anyhow!("路径包含非 UTF-8 字符"))?;
                parts.push(s.to_string());
            }
            _ => bail!("非法相对路径组件: {}", rel.display()),
        }
    }
    if parts.is_empty() {
        bail!("相对路径不能为空");
    }
    Ok(parts.join("/"))
}

fn validate_kernel_rel_path(raw: &Path) -> Result<PathBuf> {
    let clean = crate::bundle::validate_bundle_rel_path(raw)
        .with_context(|| format!("内核包包含非法路径: {}", raw.display()))?;
    if clean.as_os_str().is_empty() {
        bail!("内核包包含空路径条目");
    }
    Ok(clean)
}

fn is_valid_entry_name(file_name: &str, engine: KernelEngine) -> bool {
    let names = candidate_binary_names(engine);
    if cfg!(windows) {
        names.iter().any(|n| n.eq_ignore_ascii_case(file_name))
    } else {
        names.iter().any(|n| *n == file_name)
    }
}

fn is_tracked_component(rel_norm: &str, entry_rel_norm: &str) -> bool {
    if rel_norm == entry_rel_norm {
        return true;
    }
    let file_name = rel_norm.rsplit('/').next().unwrap_or(rel_norm);
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name == "omni.ja" {
        return true;
    }
    if matches!(
        file_name,
        "camoufox" | "camoufox-bin" | "firefox" | "Fury" | "Chromium" | "chrome"
    ) {
        return true;
    }
    matches!(
        lower_name.rsplit('.').next(),
        Some("exe" | "dll" | "so" | "dylib" | "ocx" | "com" | "scr")
    )
}

#[derive(Clone)]
struct CachedKernelVerification {
    manifest_sha256: String,
    manifest_stat: (u64, u128),
    files_stat: BTreeMap<String, (u64, u128)>,
    result: KernelVerification,
}

static VERIFICATION_CACHE: std::sync::OnceLock<
    std::sync::Mutex<HashMap<(String, PathBuf), CachedKernelVerification>>,
> = std::sync::OnceLock::new();

fn verification_cache(
) -> &'static std::sync::Mutex<HashMap<(String, PathBuf), CachedKernelVerification>> {
    VERIFICATION_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub fn invalidate_verification_cache(kernel_id: &str) {
    if let Ok(mut guard) = verification_cache().lock() {
        guard.retain(|(id, _), _| id != kernel_id);
    }
}

fn file_stat_stamp(meta: &std::fs::Metadata) -> (u64, u128) {
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (meta.len(), mtime_ns)
}

fn walk_tracked_tree_inner<T, F>(
    root: &Path,
    cur: &Path,
    entry_rel_norm: &str,
    out: &mut BTreeMap<String, T>,
    extract: &F,
) -> Result<()>
where
    F: Fn(&Path, &std::fs::Metadata) -> Result<T>,
{
    let mut children: Vec<PathBuf> = std::fs::read_dir(cur)
        .with_context(|| format!("读取内核目录失败: {}", cur.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    children.sort();

    for path in children {
        let meta = std::fs::symlink_metadata(&path)
            .with_context(|| format!("读取内核文件属性失败: {}", path.display()))?;
        if crate::paths::is_reparse_or_symlink(&meta) {
            bail!("检测到内核目录中存在符号链接或重解析点: {}", path.display());
        }
        if meta.is_dir() {
            walk_tracked_tree_inner(root, &path, entry_rel_norm, out, extract)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .with_context(|| format!("路径脱离内核根目录: {}", path.display()))?;
            let rel_norm = normalize_rel_path(rel)?;
            if is_tracked_component(&rel_norm, entry_rel_norm) {
                let val = extract(&path, &meta)?;
                out.insert(rel_norm, val);
            }
        }
    }
    Ok(())
}

fn walk_tracked_tree<T, F>(
    root: &Path,
    entry_rel_norm: &str,
    extract: F,
) -> Result<BTreeMap<String, T>>
where
    F: Fn(&Path, &std::fs::Metadata) -> Result<T>,
{
    let meta = std::fs::symlink_metadata(root)
        .with_context(|| format!("读取内核根目录属性失败: {}", root.display()))?;
    if crate::paths::is_reparse_or_symlink(&meta) || !meta.is_dir() {
        bail!("内核根目录非法或为重解析点: {}", root.display());
    }
    let mut out = BTreeMap::new();
    walk_tracked_tree_inner(root, root, entry_rel_norm, &mut out, &extract)?;
    Ok(out)
}

fn collect_tracked_files(root: &Path, entry_rel_norm: &str) -> Result<BTreeMap<String, String>> {
    walk_tracked_tree(root, entry_rel_norm, |path, _| sha256_file(path))
}

fn collect_tracked_files_with_stats(
    root: &Path,
    entry_rel_norm: &str,
) -> Result<(BTreeMap<String, String>, BTreeMap<String, (u64, u128)>)> {
    let entries = walk_tracked_tree(root, entry_rel_norm, |path, meta| {
        Ok((sha256_file(path)?, file_stat_stamp(meta)))
    })?;
    let mut hashes = BTreeMap::new();
    let mut stats = BTreeMap::new();
    for (rel, (hash, stat)) in entries {
        hashes.insert(rel.clone(), hash);
        stats.insert(rel, stat);
    }
    Ok((hashes, stats))
}

fn collect_tracked_metadata(
    root: &Path,
    entry_rel_norm: &str,
) -> Result<BTreeMap<String, (u64, u128)>> {
    walk_tracked_tree(root, entry_rel_norm, |_, meta| Ok(file_stat_stamp(meta)))
}

fn compute_manifest_digest(m: &KernelIntegrityManifest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("schema={}\n", m.schema_version).as_bytes());
    hasher.update(format!("kernel_id={}\n", m.kernel_id).as_bytes());
    hasher.update(format!("version={}\n", m.version).as_bytes());
    hasher.update(format!("archive_sha256={}\n", m.archive_sha256.to_ascii_lowercase()).as_bytes());
    hasher.update(format!("entry_rel_path={}\n", m.entry_rel_path).as_bytes());
    for (rel, hash) in &m.files {
        hasher.update(format!("{}={}\n", rel, hash.to_ascii_lowercase()).as_bytes());
    }
    hex::encode(hasher.finalize())
}

pub(crate) fn write_integrity_manifest(
    dir: &Path,
    item: &KernelCatalogItem,
    bin_path: &Path,
) -> Result<KernelIntegrityManifest> {
    write_integrity_manifest_with_archive_sha(dir, item, bin_path, &item.expected_sha256)
}

fn write_integrity_manifest_with_archive_sha(
    dir: &Path,
    item: &KernelCatalogItem,
    bin_path: &Path,
    archive_sha256: &str,
) -> Result<KernelIntegrityManifest> {
    if archive_sha256.trim().is_empty() {
        bail!("内核 `{}` 缺少可信归档摘要，无法生成完整性清单", item.name);
    }
    let rel_entry = bin_path
        .strip_prefix(dir)
        .with_context(|| format!("主程序 {} 不在内核目录 {} 内", bin_path.display(), dir.display()))?;
    validate_kernel_rel_path(rel_entry)?;
    let entry_rel_norm = normalize_rel_path(rel_entry)?;
    let files = collect_tracked_files(dir, &entry_rel_norm)?;
    if !files.contains_key(&entry_rel_norm) {
        bail!("主程序 `{entry_rel_norm}` 未进入完整性清单");
    }

    let mut manifest = KernelIntegrityManifest {
        schema_version: INTEGRITY_SCHEMA_VERSION,
        kernel_id: item.id.clone(),
        version: item.version.clone(),
        archive_sha256: archive_sha256.to_ascii_lowercase(),
        entry_rel_path: entry_rel_norm,
        files,
        manifest_sha256: String::new(),
    };
    manifest.manifest_sha256 = compute_manifest_digest(&manifest);

    let manifest_path = dir.join(INTEGRITY_MANIFEST_FILE);
    let raw = serde_json::to_vec_pretty(&manifest)?;
    std::fs::write(&manifest_path, raw)
        .with_context(|| format!("写入内核完整性清单失败: {}", manifest_path.display()))?;
    Ok(manifest)
}

fn verify_xul_in_entry_dir(entry_path: &Path, item: &KernelCatalogItem) -> Result<()> {
    let Some(want_xul) = item.expected_xul_sha256.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(root_dir) = entry_path.parent() else {
        bail!("无法定位 `{}` 所在目录以校验 xul.dll", item.name);
    };
    let xul_path = root_dir.join("xul.dll");
    let meta = std::fs::symlink_metadata(&xul_path)
        .with_context(|| format!("`{}` 缺少核心库 xul.dll", item.name))?;
    if crate::paths::is_reparse_or_symlink(&meta) || !meta.is_file() {
        bail!("`{}` 的 xul.dll 不是常规文件", item.name);
    }
    let actual = sha256_file(&xul_path)?;
    if !actual.eq_ignore_ascii_case(want_xul) {
        bail!(
            "`{}` 核心库 xul.dll 摘要校验不匹配: 期望 {}，实际 {}",
            item.name,
            want_xul,
            actual
        );
    }
    Ok(())
}

fn repair_hint_for(item: &KernelCatalogItem) -> String {
    format!(
        "请在「内核管理」中重新下载并安装 `{}`，或通过官方 .{} 安装包「校验并导入」完成修复。",
        item.name, item.archive_format
    )
}

pub fn verify_kernel_dir(dir: &Path, item: &KernelCatalogItem) -> KernelVerification {
    verify_kernel_dir_inner(dir, item, false)
}

fn verify_kernel_dir_inner(
    dir: &Path,
    item: &KernelCatalogItem,
    use_cache: bool,
) -> KernelVerification {
    let cache_key = (item.id.clone(), dir.to_path_buf());
    let drop_cache = || {
        if let Ok(mut guard) = verification_cache().lock() {
            guard.remove(&cache_key);
        }
    };

    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::NotInstalled,
                binary_path: None,
                message: None,
                repair_hint: None,
            };
        }
        Err(e) => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("无法检查内核目录 `{}`: {e}", dir.display())),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };
    if crate::paths::is_reparse_or_symlink(&meta) || !meta.is_dir() {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some(format!("内核目录 `{}` 为符号链接、重解析点或非常规目录", dir.display())),
            repair_hint: Some(repair_hint_for(item)),
        };
    }

    let manifest_path = dir.join(INTEGRITY_MANIFEST_FILE);
    let manifest_meta = match std::fs::symlink_metadata(&manifest_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            drop_cache();
            if find_binary_in_dir(dir, item.engine).is_some() {
                return KernelVerification {
                    status: KernelIntegrityStatus::MigrationRequired,
                    binary_path: None,
                    message: Some(format!(
                        "已有内核 `{}` 缺少新版完整性清单，无法确认主程序与依赖未被篡改，已阻止直接启动。",
                        item.name
                    )),
                    repair_hint: Some(repair_hint_for(item)),
                };
            }
            return KernelVerification {
                status: KernelIntegrityStatus::NotInstalled,
                binary_path: None,
                message: None,
                repair_hint: None,
            };
        }
        Err(e) => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("无法读取内核完整性清单: {e}")),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };
    if crate::paths::is_reparse_or_symlink(&manifest_meta) || !manifest_meta.is_file() {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some("内核完整性清单文件为符号链接或非常规文件".into()),
            repair_hint: Some(repair_hint_for(item)),
        };
    }
    let manifest_stat = file_stat_stamp(&manifest_meta);

    let manifest: KernelIntegrityManifest = match std::fs::read(&manifest_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    {
        Some(m) => m,
        None => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("内核 `{}` 的完整性清单已损坏或无法解析", item.name)),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };

    if manifest.schema_version != INTEGRITY_SCHEMA_VERSION
        || manifest.kernel_id != item.id
        || item.expected_sha256.is_empty()
        || !manifest.archive_sha256.eq_ignore_ascii_case(&item.expected_sha256)
    {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some(format!(
                "内核 `{}` 的完整性清单与可信目录来源不匹配（版本或归档摘要异常）",
                item.name
            )),
            repair_hint: Some(repair_hint_for(item)),
        };
    }

    let expected_digest = compute_manifest_digest(&manifest);
    if !manifest.manifest_sha256.eq_ignore_ascii_case(&expected_digest) {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some(format!("内核 `{}` 的完整性清单自身被篡改", item.name)),
            repair_hint: Some(repair_hint_for(item)),
        };
    }

    let entry_rel = match validate_kernel_rel_path(Path::new(&manifest.entry_rel_path)) {
        Ok(p) => p,
        Err(e) => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("完整性清单中的主程序路径非法: {e}")),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };
    let Some(entry_name) = entry_rel.file_name().and_then(|n| n.to_str()) else {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some("完整性清单中的主程序文件名缺失".into()),
            repair_hint: Some(repair_hint_for(item)),
        };
    };
    if !is_valid_entry_name(entry_name, item.engine) {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some(format!("完整性清单指向的主程序 `{entry_name}` 不属于该引擎")),
            repair_hint: Some(repair_hint_for(item)),
        };
    }
    if !manifest.files.contains_key(&manifest.entry_rel_path) {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some("完整性清单未覆盖主程序可执行文件".into()),
            repair_hint: Some(repair_hint_for(item)),
        };
    }

    if use_cache {
        let files_stat = match collect_tracked_metadata(dir, &manifest.entry_rel_path) {
            Ok(stats) => stats,
            Err(e) => {
                drop_cache();
                return KernelVerification {
                    status: KernelIntegrityStatus::Corrupted,
                    binary_path: None,
                    message: Some(format!("扫描内核 `{}` 完整性时发现异常: {e}", item.name)),
                    repair_hint: Some(repair_hint_for(item)),
                };
            }
        };
        if let Ok(guard) = verification_cache().lock() {
            if let Some(cached) = guard.get(&cache_key) {
                if cached.manifest_sha256 == manifest.manifest_sha256
                    && cached.manifest_stat == manifest_stat
                    && cached.files_stat == files_stat
                    && cached
                        .result
                        .binary_path
                        .as_ref()
                        .is_some_and(|p| p.is_file())
                {
                    return cached.result.clone();
                }
            }
        }
    }

    let (actual_files, files_stat) = match collect_tracked_files_with_stats(dir, &manifest.entry_rel_path) {
        Ok(f) => f,
        Err(e) => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("扫描内核 `{}` 完整性时发现异常: {e}", item.name)),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };

    for rel in actual_files.keys() {
        if !manifest.files.contains_key(rel) {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!(
                    "内核 `{}` 目录中发现未经清单一同校验的可执行或依赖文件: `{rel}`",
                    item.name
                )),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    }

    for (rel, want_hash) in &manifest.files {
        match actual_files.get(rel) {
            None => {
                drop_cache();
                return KernelVerification {
                    status: KernelIntegrityStatus::Corrupted,
                    binary_path: None,
                    message: Some(format!("内核 `{}` 缺少受保护文件: `{rel}`", item.name)),
                    repair_hint: Some(repair_hint_for(item)),
                };
            }
            Some(got_hash) if !got_hash.eq_ignore_ascii_case(want_hash) => {
                drop_cache();
                return KernelVerification {
                    status: KernelIntegrityStatus::Corrupted,
                    binary_path: None,
                    message: Some(format!(
                        "内核 `{}` 文件 `{rel}` 完整性校验失败（文件可能已被修改或损坏）",
                        item.name
                    )),
                    repair_hint: Some(repair_hint_for(item)),
                };
            }
            Some(_) => {}
        }
    }

    let entry_path = dir.join(&entry_rel);
    let entry_meta = match std::fs::symlink_metadata(&entry_path) {
        Ok(m) if !crate::paths::is_reparse_or_symlink(&m) && m.is_file() => m,
        _ => {
            drop_cache();
            return KernelVerification {
                status: KernelIntegrityStatus::Corrupted,
                binary_path: None,
                message: Some(format!("内核 `{}` 主程序文件不存在或为非法链接", item.name)),
                repair_hint: Some(repair_hint_for(item)),
            };
        }
    };
    let _ = entry_meta;

    if let Err(e) = verify_xul_in_entry_dir(&entry_path, item) {
        drop_cache();
        return KernelVerification {
            status: KernelIntegrityStatus::Corrupted,
            binary_path: None,
            message: Some(e.to_string()),
            repair_hint: Some(repair_hint_for(item)),
        };
    }

    let verified = KernelVerification {
        status: KernelIntegrityStatus::Verified,
        binary_path: Some(entry_path),
        message: None,
        repair_hint: None,
    };
    if let Ok(mut guard) = verification_cache().lock() {
        guard.insert(
            cache_key,
            CachedKernelVerification {
                manifest_sha256: manifest.manifest_sha256,
                manifest_stat,
                files_stat,
                result: verified.clone(),
            },
        );
    }
    verified
}

fn default_fallback_dirs(item: &KernelCatalogItem) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if item.id == DEFAULT_KERNEL_ID {
        dirs.push(crate::paths::core_dir());
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf))
        {
            if let Some(bin) = find_binary_in_dir(&dir, item.engine) {
                if let Some(bin_dir) = bin.parent() {
                    dirs.push(bin_dir.to_path_buf());
                }
            }
        }
    }
    dirs
}

pub fn inspect_item_installation(
    item: &KernelCatalogItem,
    custom_dir: &Path,
    fallback_dirs: &[PathBuf],
) -> KernelVerification {
    inspect_item_installation_inner(item, custom_dir, fallback_dirs, false)
}

fn inspect_item_installation_inner(
    item: &KernelCatalogItem,
    custom_dir: &Path,
    fallback_dirs: &[PathBuf],
    use_cache: bool,
) -> KernelVerification {
    // Recover from an interrupted atomic swap where old install sits in `.previous` and `custom_dir` is absent.
    if !custom_dir.exists() {
        let backup = custom_dir.with_extension("previous");
        if backup.is_dir() && verify_kernel_dir_inner(&backup, item, false).status == KernelIntegrityStatus::Verified {
            if let Err(e) = std::fs::rename(&backup, custom_dir) {
                tracing::warn!(kernel = %item.id, error = %e, "could not restore backup kernel directory");
            } else {
                invalidate_verification_cache(&item.id);
            }
        }
    }

    if custom_dir.exists() {
        return verify_kernel_dir_inner(custom_dir, item, use_cache);
    }

    let mut first_problem: Option<KernelVerification> = None;
    for dir in fallback_dirs {
        let res = verify_kernel_dir_inner(dir, item, use_cache);
        if res.status == KernelIntegrityStatus::Verified {
            return res;
        }
        if res.status != KernelIntegrityStatus::NotInstalled && first_problem.is_none() {
            first_problem = Some(res);
        }
    }

    first_problem.unwrap_or(KernelVerification {
        status: KernelIntegrityStatus::NotInstalled,
        binary_path: None,
        message: None,
        repair_hint: None,
    })
}

pub fn inspect_kernel_installation(item: &KernelCatalogItem) -> KernelVerification {
    let custom_dir = kernel_install_dir(&item.id);
    let fallbacks = default_fallback_dirs(item);
    inspect_item_installation_inner(item, &custom_dir, &fallbacks, false)
}

pub fn inspect_kernel_installation_cached(item: &KernelCatalogItem) -> KernelVerification {
    let custom_dir = kernel_install_dir(&item.id);
    let fallbacks = default_fallback_dirs(item);
    inspect_item_installation_inner(item, &custom_dir, &fallbacks, true)
}

pub fn verify_kernel(kernel_id: &str) -> Result<KernelVerification> {
    let item = find_catalog(kernel_id)
        .ok_or_else(|| anyhow::anyhow!("未知浏览器内核 `{kernel_id}`"))?;
    Ok(inspect_kernel_installation(&item))
}

pub fn verify_kernel_cached(kernel_id: &str) -> Result<KernelVerification> {
    let item = find_catalog(kernel_id)
        .ok_or_else(|| anyhow::anyhow!("未知浏览器内核 `{kernel_id}`"))?;
    Ok(inspect_kernel_installation_cached(&item))
}

pub fn find_installed_binary(item: &KernelCatalogItem) -> Option<PathBuf> {
    let verification = inspect_kernel_installation(item);
    (verification.status == KernelIntegrityStatus::Verified)
        .then_some(verification.binary_path)
        .flatten()
}

pub fn list_with_status(profile_counts: &HashMap<String, i64>) -> Vec<KernelInfo> {
    let storage = crate::paths::kernels_dir().to_string_lossy().to_string();
    let items = catalogue();
    let verifications: Vec<KernelVerification> = std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .iter()
            .map(|item| scope.spawn(move || inspect_kernel_installation_cached(item)))
            .collect();
        handles
            .into_iter()
            .zip(items.iter())
            .map(|(handle, item)| handle.join().unwrap_or_else(|_| inspect_kernel_installation_cached(item)))
            .collect()
    });
    items
        .into_iter()
        .zip(verifications)
        .map(|(item, verification)| {
            let verified = verification.status == KernelIntegrityStatus::Verified;
            let bin = if verified { verification.binary_path } else { None };
            let count = profile_counts.get(&item.id).copied().unwrap_or(0);
            KernelInfo {
                installed: verified,
                integrity_status: verification.status,
                integrity_message: verification.message,
                repair_hint: verification.repair_hint,
                binary_path: bin.map(|p| p.to_string_lossy().to_string()),
                storage_dir: storage.clone(),
                profile_count: count,
                id: item.id,
                engine: item.engine,
                name: item.name,
                version: item.version,
                major_version: item.major_version,
                description: item.description,
                download_url: item.download_url,
                archive_format: item.archive_format,
                file_size: item.file_size,
                expected_sha256: item.expected_sha256,
                is_default: item.is_default,
            }
        })
        .collect()
}

pub fn resolve_item_for_launch(
    item: &KernelCatalogItem,
    custom_dir: &Path,
    fallback_dirs: &[PathBuf],
) -> Result<ResolvedKernel> {
    let verification = inspect_item_installation(item, custom_dir, fallback_dirs);
    match verification.status {
        KernelIntegrityStatus::Verified => {
            let bin = verification.binary_path.ok_or_else(|| {
                anyhow::anyhow!("内核 `{}` 验证通过但缺少可执行路径", item.name)
            })?;
            Ok(ResolvedKernel {
                id: item.id.clone(),
                engine: item.engine,
                major_version: item.major_version,
                version: item.version.clone(),
                binary_path: bin,
            })
        }
        KernelIntegrityStatus::MigrationRequired | KernelIntegrityStatus::Corrupted => {
            let msg = verification
                .message
                .unwrap_or_else(|| format!("内核 `{}` 完整性校验失败", item.name));
            let hint = verification
                .repair_hint
                .unwrap_or_else(|| repair_hint_for(item));
            bail!("{msg} {hint}");
        }
        KernelIntegrityStatus::NotInstalled => {
            bail!(
                "内核 `{}` 尚未安装，请在「内核管理」页面一键下载安装（或通过本地压缩包导入）",
                item.name
            );
        }
    }
}

pub fn resolve_for_launch(kernel_id: Option<&str>) -> Result<ResolvedKernel> {
    let requested = kernel_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_KERNEL_ID);
    let item = find_catalog(requested)
        .ok_or_else(|| anyhow::anyhow!("未知浏览器内核 `{requested}`，请先在「内核管理」中重新选择"))?;

    // Preserve FURY_CORE developer override for the default Chromium kernel (used by tests & CLI).
    if item.engine == KernelEngine::Chromium && item.id == DEFAULT_KERNEL_ID {
        if let Ok(explicit) = std::env::var("FURY_CORE") {
            let p = PathBuf::from(&explicit);
            if p.is_file() {
                return Ok(ResolvedKernel {
                    id: item.id,
                    engine: item.engine,
                    major_version: item.major_version,
                    version: item.version,
                    binary_path: p,
                });
            }
        }
    }

    let custom_dir = kernel_install_dir(&item.id);
    let fallbacks = default_fallback_dirs(&item);
    resolve_item_for_launch(&item, &custom_dir, &fallbacks)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)
        .with_context(|| format!("读取待校验文件失败: {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn copy_dir_no_reparse_inner(src_root: &Path, cur: &Path, dst_root: &Path) -> Result<()> {
    for entry in std::fs::read_dir(cur)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if crate::paths::is_reparse_or_symlink(&meta) {
            bail!("导入目录包含不受支持的符号链接或重解析点: {}", path.display());
        }
        let rel = path.strip_prefix(src_root)?;
        let clean = validate_kernel_rel_path(rel)?;
        let out_path = dst_root.join(&clean);
        if meta.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            copy_dir_no_reparse_inner(src_root, &path, dst_root)?;
        } else if meta.is_file() {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::bundle::ensure_no_reparse_in_tree(dst_root, &clean)?;
            std::fs::copy(&path, &out_path)?;
        } else {
            bail!("导入目录包含非常规条目: {}", path.display());
        }
    }
    Ok(())
}

fn copy_dir_no_reparse(src: &Path, dst: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if crate::paths::is_reparse_or_symlink(&meta) || !meta.is_dir() {
        bail!("源目录非法或为重解析点: {}", src.display());
    }
    copy_dir_no_reparse_inner(src, src, dst)
}

fn unpack_zip(archive: &Path, into: &Path) -> Result<()> {
    let f = std::fs::File::open(archive)
        .with_context(|| format!("打开 ZIP 安装包失败: {}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(f))
        .with_context(|| format!("解析 ZIP 格式失败: {}", archive.display()))?;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let entry_name = entry
            .name()
            .map(|s| s.to_string())
            .unwrap_or_else(|_| format!("<index {i}>"));
        if entry.unix_mode().is_some_and(|m| (m & 0o170000) == 0o120000) {
            bail!("ZIP 安装包包含符号链接条目 `{entry_name}`，已拒绝解包");
        }
        let Some(rel_path) = entry.enclosed_name() else {
            bail!("ZIP 安装包包含越界或非法路径条目: {entry_name}");
        };
        let clean_rel = validate_kernel_rel_path(&rel_path)?;
        let out_path = into.join(&clean_rel);
        crate::bundle::ensure_no_reparse_in_tree(into, &clean_rel)?;
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let out_file = std::fs::File::create(&out_path)?;
            let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
            std::io::copy(&mut entry, &mut writer)?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn unpack_tar_xz(archive: &Path, into: &Path) -> Result<()> {
    let tar_path = into.with_extension("tmp.tar");
    {
        let from = std::fs::File::open(archive)
            .with_context(|| format!("打开 tar.xz 失败: {}", archive.display()))?;
        let out = std::fs::File::create(&tar_path)
            .with_context(|| format!("创建临时 tar 失败: {}", tar_path.display()))?;
        let mut reader = BufReader::with_capacity(1 << 20, from);
        let mut writer = BufWriter::with_capacity(1 << 20, out);
        if let Err(e) = lzma_rs::xz_decompress(&mut reader, &mut writer) {
            let _ = std::fs::remove_file(&tar_path);
            bail!("解压 .xz 失败 ({}): {e}", archive.display());
        }
        writer.flush()?;
    }

    let tar_res = (|| -> Result<()> {
        let tar_file = std::fs::File::open(&tar_path)?;
        let mut arch = tar::Archive::new(BufReader::with_capacity(1 << 20, tar_file));
        for entry in arch.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            if kind.is_symlink() || kind.is_hard_link() {
                bail!("tar.xz 安装包包含符号链接或硬链接条目，已拒绝解包");
            }
            if !kind.is_dir() && !kind.is_file() {
                if kind.is_pax_global_extensions()
                    || kind.is_pax_local_extensions()
                    || kind.is_gnu_longname()
                    || kind.is_gnu_longlink()
                {
                    continue;
                }
                bail!("tar.xz 安装包包含不受支持的特殊条目类型");
            }
            let raw_path = entry.path()?.into_owned();
            let clean_rel = validate_kernel_rel_path(&raw_path)?;
            let out_path = into.join(&clean_rel);
            crate::bundle::ensure_no_reparse_in_tree(into, &clean_rel)?;
            if kind.is_dir() {
                std::fs::create_dir_all(&out_path)?;
            } else {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let out_file = std::fs::File::create(&out_path)?;
                let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
                std::io::copy(&mut entry, &mut writer)?;
                writer.flush()?;
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&tar_path);
    tar_res.with_context(|| format!("解包 .tar 到 {} 失败", into.display()))?;
    Ok(())
}

pub fn install_item_from_source(
    item: &KernelCatalogItem,
    src: &Path,
    dest: &Path,
) -> Result<PathBuf> {
    if !src.exists() {
        bail!("源路径不存在: {}", src.display());
    }
    if item.expected_sha256.trim().is_empty() {
        bail!("内核 `{}` 缺少可信 SHA-256 基线，无法校验安装", item.name);
    }

    if src.is_dir() {
        let dir_check = verify_kernel_dir(src, item);
        if dir_check.status != KernelIntegrityStatus::Verified {
            let reason = dir_check
                .message
                .unwrap_or_else(|| "源目录缺少有效的官方完整性清单或文件已变更".into());
            bail!(
                "拒绝导入未通过完整性校验的内核目录 `{}`: {reason} 请改为导入官方 `.{}` 安装包或直接在线下载。",
                src.display(),
                item.archive_format
            );
        }
    } else if src.is_file() {
        let actual = sha256_file(src)?;
        if !actual.eq_ignore_ascii_case(&item.expected_sha256) {
            bail!(
                "安装包 `{}` SHA-256 校验失败: 期望 {}，实际 {}",
                src.display(),
                item.expected_sha256,
                actual
            );
        }
    } else {
        bail!("不支持的内核源类型: {}", src.display());
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = dest.with_extension("incoming");
    if staging.exists() {
        std::fs::remove_dir_all(&staging).with_context(|| {
            format!("清理临时解压目录失败，请确认无正在运行的 `{}` 浏览器窗口", item.name)
        })?;
    }
    std::fs::create_dir_all(&staging)?;

    let stage_result: Result<()> = (|| {
        if src.is_dir() {
            copy_dir_no_reparse(src, &staging)?;
        } else {
            let lower = src.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".zip") {
                unpack_zip(src, &staging)?;
            } else if lower.ends_with(".tar.xz") {
                unpack_tar_xz(src, &staging)?;
            } else {
                bail!("不支持的内核归档格式: {}（支持 .tar.xz / .zip / 已校验目录）", src.display());
            }
            let Some(bin_in_staging) = find_binary_in_dir(&staging, item.engine) else {
                bail!("解压后未在归档内找到目标内核可执行文件（{}）", item.name);
            };
            verify_xul_in_entry_dir(&bin_in_staging, item)?;
            write_integrity_manifest(&staging, item, &bin_in_staging)?;
        }

        let staged_verify = verify_kernel_dir(&staging, item);
        if staged_verify.status != KernelIntegrityStatus::Verified {
            bail!(
                "{}",
                staged_verify
                    .message
                    .unwrap_or_else(|| "内核暂存目录完整性验证失败".into())
            );
        }
        Ok(())
    })();

    if let Err(e) = stage_result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    let backup = dest.with_extension("previous");
    if backup.exists() {
        let _ = std::fs::remove_dir_all(&backup);
    }
    if dest.exists() {
        if let Err(e) = std::fs::rename(dest, &backup) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e).with_context(|| {
                format!("无法替换旧内核 `{}`，请先关闭使用该内核的浏览器窗口", item.name)
            });
        }
    }

    if let Err(e) = std::fs::rename(&staging, dest) {
        if backup.exists() {
            let _ = std::fs::rename(&backup, dest);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.into());
    }

    let final_check = verify_kernel_dir(dest, item);
    if final_check.status != KernelIntegrityStatus::Verified {
        let _ = std::fs::remove_dir_all(dest);
        if backup.exists() {
            let _ = std::fs::rename(&backup, dest);
        }
        let _ = std::fs::remove_dir_all(&staging);
        bail!(
            "安装提交后完整性复核失败，已回滚到上一份可用内核: {}",
            final_check.message.unwrap_or_default()
        );
    }

    let _ = std::fs::remove_dir_all(&backup);
    invalidate_verification_cache(&item.id);
    final_check
        .binary_path
        .ok_or_else(|| anyhow::anyhow!("安装完成后未定位到可执行文件"))
}

pub fn install_from_source(kernel_id: &str, src: &Path) -> Result<PathBuf> {
    let item = find_catalog(kernel_id)
        .ok_or_else(|| anyhow::anyhow!("未知内核 ID: {kernel_id}"))?;
    let dest = kernel_install_dir(&item.id);
    install_item_from_source(&item, src, &dest)
}

pub fn delete_kernel(kernel_id: &str) -> Result<bool> {
    invalidate_verification_cache(kernel_id);
    let dir = kernel_install_dir(kernel_id);
    if !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir).with_context(|| {
        format!("无法删除内核 `{kernel_id}`，请先关闭使用该内核的浏览器窗口")
    })?;
    Ok(true)
}

pub async fn download_and_install(
    kernel_id: String,
    downloads: Arc<Mutex<HashMap<String, KernelDownloadProgress>>>,
) -> Result<PathBuf> {
    let item = find_catalog(&kernel_id)
        .ok_or_else(|| anyhow::anyhow!("未知内核 ID: {kernel_id}"))?;

    {
        let mut map = downloads.lock().await;
        map.insert(
            kernel_id.clone(),
            KernelDownloadProgress {
                kernel_id: kernel_id.clone(),
                status: "downloading".into(),
                downloaded: 0,
                total: item.file_size,
                error: None,
            },
        );
    }

    let res = download_inner(&item, &downloads).await;
    if let Err(err) = &res {
        let mut map = downloads.lock().await;
        map.insert(
            kernel_id.clone(),
            KernelDownloadProgress {
                kernel_id,
                status: "error".into(),
                downloaded: 0,
                total: item.file_size,
                error: Some(err.to_string()),
            },
        );
    }
    res
}

async fn download_inner(
    item: &KernelCatalogItem,
    downloads: &Arc<Mutex<HashMap<String, KernelDownloadProgress>>>,
) -> Result<PathBuf> {
    let dl_dir = crate::paths::kernels_dir().join("_downloads");
    std::fs::create_dir_all(&dl_dir)?;
    let ext = &item.archive_format;
    let tmp_file = dl_dir.join(format!("{}.download.{ext}", item.id));
    let _ = std::fs::remove_file(&tmp_file);

    let client = crate::client_net::build_http_client(Duration::from_secs(1800)).await?;
    let mut resp = client.get(&item.download_url).send().await?;
    if !resp.status().is_success() {
        bail!("下载内核失败 HTTP {}: {}", resp.status().as_u16(), item.download_url);
    }
    let total = resp.content_length().unwrap_or(item.file_size);
    {
        let mut map = downloads.lock().await;
        if let Some(p) = map.get_mut(&item.id) {
            p.total = total;
        }
    }

    let file = std::fs::File::create(&tmp_file)?;
    let mut writer = BufWriter::with_capacity(512 * 1024, file);
    let mut downloaded: u64 = 0;
    let mut last_update = std::time::Instant::now();

    while let Some(bytes) = resp.chunk().await? {
        writer.write_all(&bytes)?;
        downloaded += bytes.len() as u64;
        if last_update.elapsed() >= Duration::from_millis(200) {
            let mut map = downloads.lock().await;
            if let Some(p) = map.get_mut(&item.id) {
                p.downloaded = downloaded;
                p.total = total.max(downloaded);
            }
            last_update = std::time::Instant::now();
        }
    }
    writer.flush()?;
    drop(writer);

    {
        let mut map = downloads.lock().await;
        if let Some(p) = map.get_mut(&item.id) {
            p.downloaded = downloaded;
            p.total = total.max(downloaded);
            p.status = "verifying".into();
        }
    }

    let kid = item.id.clone();
    let dl_path = tmp_file.clone();
    let installed = tokio::task::spawn_blocking(move || install_from_source(&kid, &dl_path)).await??;
    let _ = std::fs::remove_file(&tmp_file);

    let mut map = downloads.lock().await;
    map.insert(
        item.id.clone(),
        KernelDownloadProgress {
            kernel_id: item.id.clone(),
            status: "installed".into(),
            downloaded,
            total: total.max(downloaded),
            error: None,
        },
    );
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_bytes(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        hex::encode(h.finalize())
    }

    fn build_camoufox_zip(
        path: &Path,
        exe_bytes: &[u8],
        xul_bytes: &[u8],
        mozglue_bytes: &[u8],
        omni_bytes: &[u8],
    ) -> (String, String) {
        let buf = Vec::new();
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(buf));
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("camoufox/camoufox.exe", opts).unwrap();
        zw.write_all(exe_bytes).unwrap();
        zw.start_file("camoufox/xul.dll", opts).unwrap();
        zw.write_all(xul_bytes).unwrap();
        zw.start_file("camoufox/mozglue.dll", opts).unwrap();
        zw.write_all(mozglue_bytes).unwrap();
        zw.start_file("camoufox/omni.ja", opts).unwrap();
        zw.write_all(omni_bytes).unwrap();
        let raw_zip = zw.finish().unwrap().into_inner();
        std::fs::write(path, &raw_zip).unwrap();
        (sha256_bytes(&raw_zip), sha256_bytes(xul_bytes))
    }

    fn synthetic_gecko_item(zip_sha: &str, xul_sha: &str) -> KernelCatalogItem {
        KernelCatalogItem {
            id: "camoufox-159".into(),
            engine: KernelEngine::Gecko,
            name: "Firefox 159 (Test)".into(),
            version: "159.0".into(),
            major_version: 159,
            description: "test".into(),
            download_url: "https://example.invalid/camoufox.zip".into(),
            archive_format: "zip".into(),
            file_size: 1024,
            expected_sha256: zip_sha.into(),
            expected_xul_sha256: Some(xul_sha.into()),
            sha256_target: Sha256Target::Archive,
            is_default: false,
        }
    }

    #[test]
    fn catalog_contains_chromium_and_four_camoufox_versions() {
        let cat = catalogue();
        assert_eq!(cat.len(), 6);
        assert!(cat.iter().any(|k| k.id == "fury-chromium-158" && k.is_default));
        assert!(cat.iter().any(|k| k.id == "fury-chromium-157"));
        for ff in ["camoufox-159", "camoufox-158", "camoufox-156", "camoufox-152"] {
            assert!(
                cat.iter().any(|k| k.id == ff
                    && k.engine == KernelEngine::Gecko
                    && k.sha256_target == Sha256Target::Archive
                    && k.expected_sha256.len() == 64
                    && k.expected_xul_sha256.as_ref().is_some_and(|x| x.len() == 64)),
                "missing valid catalog entry for {ff}"
            );
        }
    }

    #[test]
    fn resolves_installed_zip_kernel_without_sha_mismatch_when_clean() {
        let root = std::env::temp_dir().join(format!("fury-kernel-zip-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();

        let zip_path = root.join("camoufox-test.zip");
        let (zip_sha, xul_sha) = build_camoufox_zip(
            &zip_path,
            b"camoufox-entry-v1",
            b"xul-v1",
            b"mozglue-v1",
            b"omni-v1",
        );
        let item = synthetic_gecko_item(&zip_sha, &xul_sha);
        let dest = root.join("install");

        let bin = install_item_from_source(&item, &zip_path, &dest).unwrap();
        assert!(bin.ends_with("camoufox.exe"));
        let resolved = resolve_item_for_launch(&item, &dest, &[]).unwrap();
        assert_eq!(resolved.binary_path, bin);

        // Verified directory can also be imported into another install dir.
        let dest2 = root.join("install-copy");
        let bin2 = install_item_from_source(&item, &dest, &dest2).unwrap();
        assert_eq!(
            verify_kernel_dir(&dest2, &item).status,
            KernelIntegrityStatus::Verified
        );
        assert!(bin2.is_file());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn camoufox_integrity_rejects_tampered_entry_dep_and_sideloaded_dll() {
        let root = std::env::temp_dir().join(format!("fury-kernel-tamper-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();

        let zip_path = root.join("camoufox-test.zip");
        let (zip_sha, xul_sha) = build_camoufox_zip(
            &zip_path,
            b"camoufox-entry-v1",
            b"xul-v1",
            b"mozglue-v1",
            b"omni-v1",
        );
        let item = synthetic_gecko_item(&zip_sha, &xul_sha);
        let dest = root.join("install");
        install_item_from_source(&item, &zip_path, &dest).unwrap();

        // 1. Tamper main executable (`camoufox.exe`)
        std::fs::write(dest.join("camoufox/camoufox.exe"), b"evil-entry").unwrap();
        let v1 = verify_kernel_dir(&dest, &item);
        assert_eq!(v1.status, KernelIntegrityStatus::Corrupted);
        assert!(resolve_item_for_launch(&item, &dest, &[]).is_err());

        // Restore valid install, then tamper dependency (`mozglue.dll`)
        install_item_from_source(&item, &zip_path, &dest).unwrap();
        std::fs::write(dest.join("camoufox/mozglue.dll"), b"evil-mozglue").unwrap();
        let v2 = verify_kernel_dir(&dest, &item);
        assert_eq!(v2.status, KernelIntegrityStatus::Corrupted);
        assert!(resolve_item_for_launch(&item, &dest, &[]).is_err());

        // Restore valid install, then drop rogue sideloaded DLL
        install_item_from_source(&item, &zip_path, &dest).unwrap();
        std::fs::write(dest.join("camoufox/version.dll"), b"rogue-dll").unwrap();
        let v3 = verify_kernel_dir(&dest, &item);
        assert_eq!(v3.status, KernelIntegrityStatus::Corrupted);
        assert!(resolve_item_for_launch(&item, &dest, &[]).is_err());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn failed_install_preserves_existing_verified_install_and_refuses_unverified_dir() {
        let root = std::env::temp_dir().join(format!("fury-kernel-rollback-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();

        let good_zip = root.join("good.zip");
        let (zip_sha, xul_sha) = build_camoufox_zip(
            &good_zip,
            b"camoufox-good",
            b"xul-good",
            b"mozglue-good",
            b"omni-good",
        );
        let item = synthetic_gecko_item(&zip_sha, &xul_sha);
        let dest = root.join("install");
        install_item_from_source(&item, &good_zip, &dest).unwrap();

        // Wrong archive hash fails BEFORE replacing `dest`.
        let bad_zip = root.join("bad.zip");
        build_camoufox_zip(&bad_zip, b"evil", b"xul-bad", b"m-bad", b"o-bad");
        assert!(install_item_from_source(&item, &bad_zip, &dest).is_err());
        assert_eq!(
            verify_kernel_dir(&dest, &item).status,
            KernelIntegrityStatus::Verified
        );

        // Unverified directory import without manifest is rejected.
        let unverified_dir = root.join("unverified");
        std::fs::create_dir_all(&unverified_dir).unwrap();
        std::fs::write(unverified_dir.join("camoufox.exe"), b"unverified").unwrap();
        std::fs::write(unverified_dir.join("xul.dll"), b"xul-good").unwrap();
        assert!(install_item_from_source(&item, &unverified_dir, &dest).is_err());
        assert_eq!(
            verify_kernel_dir(&dest, &item).status,
            KernelIntegrityStatus::Verified
        );

        // Existing install without manifest requires migration and refuses launch,
        // and installing the good zip migrates it to Verified.
        std::fs::remove_file(dest.join(INTEGRITY_MANIFEST_FILE)).unwrap();
        assert_eq!(
            verify_kernel_dir(&dest, &item).status,
            KernelIntegrityStatus::MigrationRequired
        );
        assert!(resolve_item_for_launch(&item, &dest, &[]).is_err());

        install_item_from_source(&item, &good_zip, &dest).unwrap();
        assert_eq!(
            verify_kernel_dir(&dest, &item).status,
            KernelIntegrityStatus::Verified
        );
        assert!(resolve_item_for_launch(&item, &dest, &[]).is_ok());

        // Interrupted swap recovery: if `dest` is missing and `.previous` is verified,
        // `inspect_item_installation` restores `.previous` -> `dest`.
        let backup = dest.with_extension("previous");
        std::fs::rename(&dest, &backup).unwrap();
        assert!(!dest.exists());
        let resolved = resolve_item_for_launch(&item, &dest, &[]).unwrap();
        assert!(dest.is_dir());
        assert!(!backup.exists());
        assert!(resolved.binary_path.starts_with(&dest));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cached_verification_hits_on_unchanged_dir_and_invalidates_on_tamper() {
        let root = std::env::temp_dir().join(format!("fury-kernel-cache-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();

        let zip_path = root.join("good.zip");
        let (zip_sha, xul_sha) = build_camoufox_zip(
            &zip_path,
            b"camoufox-exe-bytes",
            b"xul-dll-bytes",
            b"mozglue-dll-bytes",
            b"omni-ja-bytes",
        );
        let item = synthetic_gecko_item(&zip_sha, &xul_sha);
        let dest = root.join("install");
        install_item_from_source(&item, &zip_path, &dest).unwrap();

        // Cold cached verify computes SHA-256 and populates cache.
        let v1 = verify_kernel_dir_inner(&dest, &item, true);
        assert_eq!(v1.status, KernelIntegrityStatus::Verified);

        // Second call with unchanged files hits cache.
        let v2 = verify_kernel_dir_inner(&dest, &item, true);
        assert_eq!(v2.status, KernelIntegrityStatus::Verified);

        // Tampering a tracked file invalidates stat snapshot and reports Corrupted immediately.
        std::fs::write(dest.join("camoufox/mozglue.dll"), b"tampered-different-len").unwrap();
        let v3 = verify_kernel_dir_inner(&dest, &item, true);
        assert_eq!(v3.status, KernelIntegrityStatus::Corrupted);

        // Restoring and then dropping an untracked DLL also invalidates cache immediately.
        install_item_from_source(&item, &zip_path, &dest).unwrap();
        assert_eq!(verify_kernel_dir_inner(&dest, &item, true).status, KernelIntegrityStatus::Verified);
        std::fs::write(dest.join("camoufox/version.dll"), b"sideloaded").unwrap();
        let v4 = verify_kernel_dir_inner(&dest, &item, true);
        assert_eq!(v4.status, KernelIntegrityStatus::Corrupted);

        invalidate_verification_cache(&item.id);
        std::fs::remove_dir_all(&root).ok();
    }
}
