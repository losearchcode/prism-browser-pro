// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pre-launch environment integrity & anomaly lock guard.
//!
//! Compares a profile's current launch environment (exit IP, country, kernel,
//! proxy identity, and core persona/fingerprint hash) against the last baseline
//! recorded on SQLite. When unexpected drift is detected, the guard locks the
//! profile before starting the browser and returns structured diff details so
//! the operator can inspect and decide whether to unlock or keep locked.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::{ProfileLaunchGuardRow, Store};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchBaselineSnapshot {
    pub exit_ip: Option<String>,
    pub exit_country: Option<String>,
    pub exit_timezone: Option<String>,
    pub kernel_id: Option<String>,
    pub proxy_fingerprint: Option<String>,
    pub fingerprint_hash: String,
    pub fingerprint_summary: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAnomaly {
    pub field: String,
    pub label: String,
    pub expected: String,
    pub actual: String,
    pub severity: String, // "high" | "medium"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileLaunchGuardStatus {
    pub profile_id: String,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub anomalies: Vec<LaunchAnomaly>,
    pub baseline: Option<LaunchBaselineSnapshot>,
    pub locked_at: Option<String>,
    pub unlocked_at: Option<String>,
    pub last_launch_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchIntegrityCheckResult {
    pub allowed: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub anomalies: Vec<LaunchAnomaly>,
    pub baseline: Option<LaunchBaselineSnapshot>,
    pub current: LaunchBaselineSnapshot,
}

pub fn compute_fingerprint_summary_hash(summary: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (k, v) in summary {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

fn row_to_status(row: ProfileLaunchGuardRow) -> ProfileLaunchGuardStatus {
    let anomalies: Vec<LaunchAnomaly> = row
        .anomalies_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();

    let baseline = row.last_fingerprint_hash.clone().map(|hash| {
        let summary: BTreeMap<String, String> = row
            .last_fingerprint_summary_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        LaunchBaselineSnapshot {
            exit_ip: row.last_exit_ip.clone(),
            exit_country: row.last_exit_country.clone(),
            exit_timezone: row.last_exit_timezone.clone(),
            kernel_id: row.last_kernel_id.clone(),
            proxy_fingerprint: row.last_proxy_fingerprint.clone(),
            fingerprint_hash: hash,
            fingerprint_summary: summary,
        }
    });

    ProfileLaunchGuardStatus {
        profile_id: row.profile_id,
        locked: row.locked,
        lock_reason: row.lock_reason,
        anomalies,
        baseline,
        locked_at: row.locked_at,
        unlocked_at: row.unlocked_at,
        last_launch_at: row.last_launch_at,
    }
}

fn normalize_opt(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn diff_summary_fields(
    expected: &BTreeMap<String, String>,
    actual: &BTreeMap<String, String>,
) -> Vec<LaunchAnomaly> {
    let labels = [
        ("persona_id", "设备画像"),
        ("os", "操作系统"),
        ("gpu", "GPU / WebGL"),
        ("screen", "屏幕分辨率"),
        ("cpu_cores", "CPU 核心数"),
        ("memory_gb", "内存容量"),
        ("timezone", "时区"),
        ("languages", "语言列表"),
        ("fp_seed", "指纹种子"),
    ];
    let mut diffs = Vec::new();
    for (key, label) in labels {
        let exp = expected.get(key).map(String::as_str).unwrap_or("").trim();
        let act = actual.get(key).map(String::as_str).unwrap_or("").trim();
        if exp != act {
            diffs.push(LaunchAnomaly {
                field: format!("fingerprint.{key}"),
                label: label.to_string(),
                expected: if exp.is_empty() { "(空)".into() } else { exp.into() },
                actual: if act.is_empty() { "(空)".into() } else { act.into() },
                severity: "medium".to_string(),
            });
        }
    }
    if diffs.is_empty() {
        diffs.push(LaunchAnomaly {
            field: "fingerprint_hash".to_string(),
            label: "核心指纹参数".to_string(),
            expected: "与上次基线一致".to_string(),
            actual: "指纹参数哈希已变更".to_string(),
            severity: "medium".to_string(),
        });
    }
    diffs
}

pub async fn get_guard_status(
    store: &Store,
    profile_id: &str,
) -> anyhow::Result<ProfileLaunchGuardStatus> {
    match store.get_launch_guard(profile_id).await? {
        Some(row) => Ok(row_to_status(row)),
        None => Ok(ProfileLaunchGuardStatus {
            profile_id: profile_id.to_string(),
            locked: false,
            lock_reason: None,
            anomalies: Vec::new(),
            baseline: None,
            locked_at: None,
            unlocked_at: None,
            last_launch_at: None,
        }),
    }
}

pub async fn evaluate_and_lock_if_anomalous(
    store: &Store,
    profile_id: &str,
    current: &LaunchBaselineSnapshot,
    check_ip: bool,
    check_country: bool,
) -> anyhow::Result<LaunchIntegrityCheckResult> {
    let existing = store.get_launch_guard(profile_id).await?;
    let Some(row) = existing else {
        return Ok(LaunchIntegrityCheckResult {
            allowed: true,
            locked: false,
            lock_reason: None,
            anomalies: Vec::new(),
            baseline: None,
            current: current.clone(),
        });
    };

    let status = row_to_status(row);
    if status.locked {
        return Ok(LaunchIntegrityCheckResult {
            allowed: false,
            locked: true,
            lock_reason: status
                .lock_reason
                .or_else(|| Some("环境处于锁定状态，需由用户确认解锁后才能启动".into())),
            anomalies: status.anomalies,
            baseline: status.baseline,
            current: current.clone(),
        });
    }

    let Some(baseline) = status.baseline else {
        return Ok(LaunchIntegrityCheckResult {
            allowed: true,
            locked: false,
            lock_reason: None,
            anomalies: Vec::new(),
            baseline: None,
            current: current.clone(),
        });
    };

    let mut anomalies = Vec::new();

    if check_ip {
        if let Some(exp_ip) = normalize_opt(baseline.exit_ip.as_deref()) {
            let act_ip = normalize_opt(current.exit_ip.as_deref()).unwrap_or_else(|| "(未知/无)".into());
            if exp_ip != act_ip {
                anomalies.push(LaunchAnomaly {
                    field: "exit_ip".to_string(),
                    label: "代理出口 IP".to_string(),
                    expected: exp_ip,
                    actual: act_ip,
                    severity: "high".to_string(),
                });
            }
        }
    }

    if check_country {
        if let Some(exp_cc) = normalize_opt(baseline.exit_country.as_deref()) {
            let act_cc =
                normalize_opt(current.exit_country.as_deref()).unwrap_or_else(|| "(未知/无)".into());
            if !exp_cc.eq_ignore_ascii_case(&act_cc) {
                anomalies.push(LaunchAnomaly {
                    field: "exit_country".to_string(),
                    label: "出口国家/地区".to_string(),
                    expected: exp_cc,
                    actual: act_cc,
                    severity: "high".to_string(),
                });
            }
        }
    }

    if let Some(exp_proxy) = normalize_opt(baseline.proxy_fingerprint.as_deref()) {
        let act_proxy = normalize_opt(current.proxy_fingerprint.as_deref())
            .unwrap_or_else(|| "(无代理)".into());
        if exp_proxy != act_proxy {
            anomalies.push(LaunchAnomaly {
                field: "proxy_fingerprint".to_string(),
                label: "绑定代理出口配置".to_string(),
                expected: exp_proxy,
                actual: act_proxy,
                severity: "high".to_string(),
            });
        }
    }

    if let Some(exp_kernel) = normalize_opt(baseline.kernel_id.as_deref()) {
        let act_kernel =
            normalize_opt(current.kernel_id.as_deref()).unwrap_or_else(|| "(未知)".into());
        if exp_kernel != act_kernel {
            anomalies.push(LaunchAnomaly {
                field: "kernel_id".to_string(),
                label: "浏览器内核".to_string(),
                expected: exp_kernel,
                actual: act_kernel,
                severity: "high".to_string(),
            });
        }
    }

    if !baseline.fingerprint_hash.is_empty() && baseline.fingerprint_hash != current.fingerprint_hash {
        anomalies.extend(diff_summary_fields(
            &baseline.fingerprint_summary,
            &current.fingerprint_summary,
        ));
    }

    if anomalies.is_empty() {
        return Ok(LaunchIntegrityCheckResult {
            allowed: true,
            locked: false,
            lock_reason: None,
            anomalies,
            baseline: Some(baseline),
            current: current.clone(),
        });
    }

    let summary_text = anomalies
        .iter()
        .map(|a| a.label.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let lock_reason = format!("检测到关键环境参数与上次启动不一致（{summary_text}），已自动锁定窗口");
    let anomalies_json = serde_json::to_string(&anomalies)?;
    store
        .set_launch_guard_locked(profile_id, true, &lock_reason, &anomalies_json)
        .await?;

    Ok(LaunchIntegrityCheckResult {
        allowed: false,
        locked: true,
        lock_reason: Some(lock_reason),
        anomalies,
        baseline: Some(baseline),
        current: current.clone(),
    })
}

pub async fn record_successful_launch_baseline(
    store: &Store,
    profile_id: &str,
    snapshot: &LaunchBaselineSnapshot,
) -> anyhow::Result<()> {
    let summary_json = serde_json::to_string(&snapshot.fingerprint_summary)?;
    store
        .upsert_launch_guard_baseline(
            profile_id,
            snapshot.exit_ip.as_deref(),
            snapshot.exit_country.as_deref(),
            snapshot.exit_timezone.as_deref(),
            snapshot.kernel_id.as_deref(),
            snapshot.proxy_fingerprint.as_deref(),
            &snapshot.fingerprint_hash,
            &summary_json,
        )
        .await
}

pub async fn unlock_guard(store: &Store, profile_id: &str) -> anyhow::Result<ProfileLaunchGuardStatus> {
    store.unlock_launch_guard(profile_id).await?;
    get_guard_status(store, profile_id).await
}

pub async fn lock_guard(
    store: &Store,
    profile_id: &str,
    reason: Option<&str>,
) -> anyhow::Result<ProfileLaunchGuardStatus> {
    let msg = reason
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("用户手动锁定该环境窗口");
    store.set_launch_guard_locked(profile_id, true, msg, "[]").await?;
    get_guard_status(store, profile_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Profile;

    fn sample_snapshot(ip: &str, country: &str, kernel: &str, seed: &str) -> LaunchBaselineSnapshot {
        let mut summary = BTreeMap::new();
        summary.insert("persona_id".into(), "win11-rtx4060".into());
        summary.insert("os".into(), "Windows 11".into());
        summary.insert("gpu".into(), "RTX 4060".into());
        summary.insert("fp_seed".into(), seed.into());
        let hash = compute_fingerprint_summary_hash(&summary);
        LaunchBaselineSnapshot {
            exit_ip: Some(ip.into()),
            exit_country: Some(country.into()),
            exit_timezone: Some("America/New_York".into()),
            kernel_id: Some(kernel.into()),
            proxy_fingerprint: Some(format!("socks5://1.2.3.4:1080|{ip}")),
            fingerprint_hash: hash,
            fingerprint_summary: summary,
        }
    }

    async fn setup_store_with_profile(name: &str) -> (Store, String, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("fury-guard-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let store = Store::open_for_tests(&root.join("fury.db")).await.unwrap();
        let p = Profile {
            id: format!("prof-{name}"),
            project_id: None,
            project_name: None,
            name: "test".into(),
            notes: "".into(),
            tags: vec![],
            status: "".into(),
            blocklists: vec![],
            inline_lists: vec![],
            persona_id: "windows-11-rtx4060-1920x1080".into(),
            fp_seed: 123,
            allow_no_proxy: true,
            proxy: None,
            proxy_id: None,
            timezone: None,
            languages: None,
            overrides: Default::default(),
            kernel_id: Some("fury-chromium-158".into()),
            start_urls: vec![],
            last_opened_at: None,
        };
        let id = store.upsert_profile(&p).await.unwrap();
        (store, id, root)
    }

    #[tokio::test]
    async fn allows_first_and_matching_launch() {
        let (store, id, root) = setup_store_with_profile("ok").await;
        let snap = sample_snapshot("203.0.113.10", "US", "fury-chromium-158", "123");

        let first = evaluate_and_lock_if_anomalous(&store, &id, &snap, true, true)
            .await
            .unwrap();
        assert!(first.allowed);
        assert!(!first.locked);

        record_successful_launch_baseline(&store, &id, &snap)
            .await
            .unwrap();

        let second = evaluate_and_lock_if_anomalous(&store, &id, &snap, true, true)
            .await
            .unwrap();
        assert!(second.allowed);
        assert!(second.anomalies.is_empty());

        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn locks_on_ip_kernel_or_fingerprint_drift_until_unlocked() {
        let (store, id, root) = setup_store_with_profile("drift").await;
        let base = sample_snapshot("203.0.113.10", "US", "fury-chromium-158", "123");
        record_successful_launch_baseline(&store, &id, &base)
            .await
            .unwrap();

        let drifted = sample_snapshot("198.51.100.88", "DE", "camoufox-159", "999");
        let check = evaluate_and_lock_if_anomalous(&store, &id, &drifted, true, true)
            .await
            .unwrap();
        assert!(!check.allowed);
        assert!(check.locked);
        assert!(check.anomalies.iter().any(|a| a.field == "exit_ip"));
        assert!(check.anomalies.iter().any(|a| a.field == "exit_country"));
        assert!(check.anomalies.iter().any(|a| a.field == "kernel_id"));

        // Even reverting back stays locked until explicit operator unlock.
        let blocked = evaluate_and_lock_if_anomalous(&store, &id, &base, true, true)
            .await
            .unwrap();
        assert!(!blocked.allowed);
        assert!(blocked.locked);

        let unlocked = unlock_guard(&store, &id).await.unwrap();
        assert!(!unlocked.locked);
        assert!(
            unlocked.baseline.is_none(),
            "explicit unlock must clear the stale baseline so the next launch is accepted"
        );

        // Launching immediately with the drifted snapshot after unlock must be
        // allowed even before record_successful_launch_baseline runs.
        let immediately_allowed = evaluate_and_lock_if_anomalous(&store, &id, &drifted, true, true)
            .await
            .unwrap();
        assert!(immediately_allowed.allowed);
        assert!(!immediately_allowed.locked);

        // Now operator confirms the new baseline.
        record_successful_launch_baseline(&store, &id, &drifted)
            .await
            .unwrap();
        let after = evaluate_and_lock_if_anomalous(&store, &id, &drifted, true, true)
            .await
            .unwrap();
        assert!(after.allowed);

        // Subsequent drift after recording the new baseline locks again.
        let drifted_again = sample_snapshot("198.51.100.99", "GB", "camoufox-159", "999");
        let relocked = evaluate_and_lock_if_anomalous(&store, &id, &drifted_again, true, true)
            .await
            .unwrap();
        assert!(!relocked.allowed);
        assert!(relocked.locked);
        assert!(relocked.anomalies.iter().any(|a| a.field == "exit_ip"));

        std::fs::remove_dir_all(&root).ok();
    }
}
