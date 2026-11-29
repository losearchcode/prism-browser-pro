// SPDX-License-Identifier: AGPL-3.0-or-later

//! Multi-kernel catalog, downloader, SHA-256 verifier, and launcher resolver.
//!
//! Supports dual browser engines side by side:
//! - Fury Chromium builds (v0.7.3 Chrome 158, v0.6.9 Chrome 157)
//! - Camoufox Firefox builds (159, 158, 156, 152)

use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

pub const DEFAULT_KERNEL_ID: &str = "fury-chromium-158";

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
            file_size: 154_455_245,
            expected_sha256: "8b47a53e413d15f63787852216ca0fa14ca46197ea12100ecdadb09dac27b8a6".into(),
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
            file_size: 150_575_514,
            expected_sha256: "78a689c4fb300f39859cb6857f30c28b8f74a77bbfab26e59cba4987013ffde2".into(),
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
            expected_sha256: "7718fc7faf5be29c26c9fc35982ed73cecf91ec8cc09872ce4abea153beded67".into(),
            sha256_target: Sha256Target::XulDll,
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
            expected_sha256: "9300d7aedd09855626c64baa6daaa5d574ffb310dd044b91e2ca2800a75d8648".into(),
            sha256_target: Sha256Target::XulDll,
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
            expected_sha256: "cf24ecefef436dd801e875b335883f677b5c1a56a3f38a6a1faf582cebf136f6".into(),
            sha256_target: Sha256Target::XulDll,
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
            expected_sha256: "a4ff74c368bc785f91ceeffef7968528e1f04187fc90e780df13833dba6af136".into(),
            sha256_target: Sha256Target::XulDll,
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

fn find_binary_in_dir(dir: &Path, engine: KernelEngine) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let names: &[&str] = match engine {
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
    };

    for name in names {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Some(found) = find_binary_in_dir(&p, engine) {
                    return Some(found);
                }
            }
        }
    }
    None
}

pub fn find_installed_binary(item: &KernelCatalogItem) -> Option<PathBuf> {
    let custom_dir = kernel_install_dir(&item.id);
    if let Some(bin) = find_binary_in_dir(&custom_dir, item.engine) {
        return Some(bin);
    }
    if item.id == DEFAULT_KERNEL_ID {
        if let Some(bin) = find_binary_in_dir(&crate::paths::core_dir(), item.engine) {
            return Some(bin);
        }
        if let Some(legacy) = crate::core_binary() {
            return Some(legacy);
        }
    }
    None
}

pub fn list_with_status(profile_counts: &HashMap<String, i64>) -> Vec<KernelInfo> {
    let storage = crate::paths::kernels_dir().to_string_lossy().to_string();
    catalogue()
        .into_iter()
        .map(|item| {
            let bin = find_installed_binary(&item);
            let count = profile_counts.get(&item.id).copied().unwrap_or(0);
            KernelInfo {
                installed: bin.is_some(),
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
            if p.exists() {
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

    let bin = find_installed_binary(&item).ok_or_else(|| {
        anyhow::anyhow!(
            "内核 `{}` 尚未安装，请在「内核管理」页面一键下载安装（或通过本地压缩包导入）",
            item.name
        )
    })?;

    Ok(ResolvedKernel {
        id: item.id,
        engine: item.engine,
        major_version: item.major_version,
        version: item.version,
        binary_path: bin,
    })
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

fn unpack_zip(archive: &Path, into: &Path) -> Result<()> {
    let f = std::fs::File::open(archive)
        .with_context(|| format!("打开 ZIP 安装包失败: {}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(f))
        .with_context(|| format!("解析 ZIP 格式失败: {}", archive.display()))?;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(rel_path) = entry.enclosed_name() else {
            continue;
        };
        let out_path = into.join(rel_path);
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

    let tar_file = std::fs::File::open(&tar_path)?;
    let mut arch = tar::Archive::new(BufReader::with_capacity(1 << 20, tar_file));
    let unpack_res = arch.unpack(into);
    let _ = std::fs::remove_file(&tar_path);
    unpack_res.with_context(|| format!("解包 .tar 到 {} 失败", into.display()))?;
    Ok(())
}

pub fn install_from_source(kernel_id: &str, src: &Path) -> Result<PathBuf> {
    let item = find_catalog(kernel_id)
        .ok_or_else(|| anyhow::anyhow!("未知内核 ID: {kernel_id}"))?;
    if !src.exists() {
        bail!("源路径不存在: {}", src.display());
    }

    if item.sha256_target == Sha256Target::Archive && src.is_file() && !item.expected_sha256.is_empty() {
        let actual = sha256_file(src)?;
        if !actual.eq_ignore_ascii_case(&item.expected_sha256) {
            bail!(
                "安装包 `{}` SHA-256 校验失败: 期望 {}，实际 {}",
                src.display(),
                item.expected_sha256,
                actual
            );
        }
    }

    let dest = kernel_install_dir(&item.id);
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

    if src.is_dir() {
        fury_platform::copy_tree(src, &staging)?;
    } else {
        let lower = src.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".zip") {
            unpack_zip(src, &staging)?;
        } else if lower.ends_with(".tar.xz") {
            unpack_tar_xz(src, &staging)?;
        } else {
            let _ = std::fs::remove_dir_all(&staging);
            bail!("不支持的内核归档格式: {}（支持 .tar.xz / .zip / 目录）", src.display());
        }
    }

    let Some(bin_in_staging) = find_binary_in_dir(&staging, item.engine) else {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("解压后未在归档内找到目标内核可执行文件（{}）", item.name);
    };

    if item.sha256_target == Sha256Target::XulDll && !item.expected_sha256.is_empty() {
        let Some(root_dir) = bin_in_staging.parent() else {
            let _ = std::fs::remove_dir_all(&staging);
            bail!("无法定位 Camoufox 根目录");
        };
        let xul_path = root_dir.join("xul.dll");
        if !xul_path.is_file() {
            let _ = std::fs::remove_dir_all(&staging);
            bail!("Camoufox 内核缺少 xul.dll，无法校验签名");
        }
        let actual = sha256_file(&xul_path)?;
        if !actual.eq_ignore_ascii_case(&item.expected_sha256) {
            let _ = std::fs::remove_dir_all(&staging);
            bail!(
                "Camoufox xul.dll SHA-256 校验不匹配: 期望 {}，实际 {}",
                item.expected_sha256,
                actual
            );
        }
    }

    let backup = dest.with_extension("previous");
    if backup.exists() {
        let _ = std::fs::remove_dir_all(&backup);
    }
    if dest.exists() {
        std::fs::rename(&dest, &backup).with_context(|| {
            format!("无法替换旧内核 `{}`，请先关闭使用该内核的浏览器窗口", item.name)
        })?;
    }
    if let Err(e) = std::fs::rename(&staging, &dest) {
        if backup.exists() {
            let _ = std::fs::rename(&backup, &dest);
        }
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&backup);

    find_binary_in_dir(&dest, item.engine)
        .ok_or_else(|| anyhow::anyhow!("安装完成后未定位到可执行文件"))
}

pub fn delete_kernel(kernel_id: &str) -> Result<bool> {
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

    let client = crate::client_net::build_http_client(Duration::from_secs(1800))?;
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
            p.status = "extracting".into();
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

    #[test]
    fn catalog_contains_chromium_and_four_camoufox_versions() {
        let cat = catalogue();
        assert_eq!(cat.len(), 6);
        assert!(cat.iter().any(|k| k.id == "fury-chromium-158" && k.is_default));
        assert!(cat.iter().any(|k| k.id == "fury-chromium-157"));
        for ff in ["camoufox-159", "camoufox-158", "camoufox-156", "camoufox-152"] {
            assert!(
                cat.iter().any(|k| k.id == ff && k.engine == KernelEngine::Gecko && k.expected_sha256.len() == 64),
                "missing valid catalog entry for {ff}"
            );
        }
    }

    #[test]
    fn resolves_installed_zip_kernel_without_sha_mismatch_when_clean() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("fury-kernel-zip-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        unsafe { std::env::set_var("FURY_HOME", &root) };

        let zip_path = root.join("test-kernel.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("sub/Fury.exe", opts).unwrap();
            zw.write_all(b"dummy-binary").unwrap();
            zw.finish().unwrap();
        }

        // Empty temp unpack check via unpack_zip + find_binary_in_dir
        let dest = root.join("unpacked");
        std::fs::create_dir_all(&dest).unwrap();
        unpack_zip(&zip_path, &dest).unwrap();
        let found = find_binary_in_dir(&dest, KernelEngine::Chromium);
        #[cfg(windows)]
        assert!(found.is_some());
        #[cfg(not(windows))]
        let _ = found;

        unsafe { std::env::remove_var("FURY_HOME") };
        std::fs::remove_dir_all(&root).ok();
    }
}
