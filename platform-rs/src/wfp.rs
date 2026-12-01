// SPDX-License-Identifier: AGPL-3.0-or-later

//! Windows Filtering Platform (WFP) dynamic per-application outbound policy.
//!
//! Enforces OS-level fail-closed outbound boundaries on Windows for profiles running
//! in strict system isolation mode:
//! - Blocks direct IPv4/IPv6 outbound TCP/UDP/DNS connections from browser binaries.
//! - Permits only IPv4 loopback TCP (`127.0.0.1:<relay_port>`) to each active
//!   profile's local relay, while preserving sibling profiles sharing the same
//!   browser executable.
//! - Uses `FWPM_SESSION_FLAG_DYNAMIC` so all filters vanish automatically when the
//!   agent process closes or crashes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WfpAvailability {
    pub supported_os: bool,
    pub elevated: bool,
    pub bfe_accessible: bool,
    pub reason: Option<String>,
}

pub fn probe_availability() -> WfpAvailability {
    #[cfg(windows)]
    {
        win::probe_availability()
    }
    #[cfg(not(windows))]
    {
        WfpAvailability {
            supported_os: false,
            elevated: false,
            bfe_accessible: false,
            reason: Some("仅 Windows 支持 WFP 内核级出站过滤".into()),
        }
    }
}

#[derive(Debug)]
struct ProfileEntry {
    app_paths: Vec<PathBuf>,
    app_ids: Vec<Vec<u8>>,
    relay_port: u16,
    strict: bool,
    permit_filter_ids: Vec<u64>,
}

#[derive(Debug, Default)]
struct StrictAppRef {
    ref_count: usize,
    block_v4_id: u64,
    block_v6_id: u64,
}

#[derive(Default)]
struct WfpState {
    profiles: HashMap<String, ProfileEntry>,
    strict_app_refs: BTreeMap<Vec<u8>, StrictAppRef>,
    #[cfg(windows)]
    engine_handle: isize,
}

#[cfg(windows)]
impl Drop for WfpState {
    fn drop(&mut self) {
        if self.engine_handle != 0 {
            win::close_engine(self.engine_handle);
            self.engine_handle = 0;
        }
    }
}

pub struct WfpPolicyManager {
    state: Mutex<WfpState>,
}

impl Default for WfpPolicyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl WfpPolicyManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(WfpState::default()),
        }
    }

    pub fn active_strict_count(&self) -> usize {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.profiles.values().filter(|p| p.strict).count()
    }

    pub fn is_profile_wfp_enforced(&self, profile_id: &str) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.profiles.get(profile_id).is_some_and(|p| {
            p.strict || p.app_ids.iter().any(|id| guard.strict_app_refs.contains_key(id))
        })
    }

    pub fn register_profile(
        &self,
        profile_id: &str,
        app_paths: &[PathBuf],
        allowed_relay_port: u16,
        strict: bool,
    ) -> io::Result<bool> {
        // Ensure clean state if re-registering an id.
        self.unregister_profile(profile_id);

        #[cfg(not(windows))]
        {
            let _ = allowed_relay_port;
            if strict {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "当前操作系统不支持 Windows WFP 系统级严格隔离",
                ));
            }
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.profiles.insert(
                profile_id.to_string(),
                ProfileEntry {
                    app_paths: app_paths.to_vec(),
                    app_ids: Vec::new(),
                    relay_port: allowed_relay_port,
                    strict: false,
                    permit_filter_ids: Vec::new(),
                },
            );
            Ok(false)
        }

        #[cfg(windows)]
        {
            win::register_profile_impl(&self.state, profile_id, app_paths, allowed_relay_port, strict)
        }
    }

    pub fn unregister_profile(&self, profile_id: &str) {
        #[cfg(not(windows))]
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.profiles.remove(profile_id);
        }

        #[cfg(windows)]
        {
            win::unregister_profile_impl(&self.state, profile_id);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
        FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmFilterDeleteById0, FwpmFreeMemory0,
        FwpmGetAppIdFromFileName0, FwpmSubLayerAdd0, FwpmTransactionAbort0, FwpmTransactionBegin0,
        FwpmTransactionCommit0, FWPM_ACTION0, FWPM_CONDITION_ALE_APP_ID, FWPM_CONDITION_IP_PROTOCOL,
        FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_REMOTE_PORT, FWPM_DISPLAY_DATA0,
        FWPM_FILTER0, FWPM_FILTER_CONDITION0, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_SESSION0, FWPM_SESSION_FLAG_DYNAMIC, FWPM_SUBLAYER0,
        FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_BYTE_BLOB, FWP_BYTE_BLOB_TYPE, FWP_MATCH_EQUAL,
        FWP_UINT16, FWP_UINT8, FWP_V4_ADDR_AND_MASK, FWP_V4_ADDR_MASK,
    };
    use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;

    const IPPROTO_TCP_U8: u8 = 6;
    const WEIGHT_PERMIT: u8 = 100;
    const WEIGHT_BLOCK: u8 = 10;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn guid_from_label(label: &str) -> GUID {
        let digest = Sha256::digest(label.as_bytes());
        let b = digest.as_slice();
        GUID {
            data1: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            data2: u16::from_le_bytes([b[4], b[5]]),
            data3: u16::from_le_bytes([b[6], b[7]]),
            data4: [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
        }
    }

    fn sublayer_guid() -> GUID {
        guid_from_label("prism-browser-pro:wfp:sublayer:v1")
    }

    fn strip_verbatim_prefix(path: &std::path::Path) -> PathBuf {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{rest}"))
        } else if let Some(rest) = s.strip_prefix(r"\\?\") {
            PathBuf::from(rest)
        } else {
            path.to_path_buf()
        }
    }

    fn open_dynamic_engine() -> io::Result<isize> {
        let mut name = wide("Prism Browser Pro Outbound Isolation");
        let mut desc = wide("Session-scoped per-profile outbound isolation filters");
        let mut session = FWPM_SESSION0::default();
        session.displayData = FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: desc.as_mut_ptr(),
        };
        session.flags = FWPM_SESSION_FLAG_DYNAMIC;

        let mut engine: HANDLE = ptr::null_mut();
        let status = unsafe { FwpmEngineOpen0(ptr::null(), RPC_C_AUTHN_WINNT, ptr::null(), &session, &mut engine) };
        if status != 0 || engine.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("打开 Windows WFP 会话失败 (status=0x{status:08x})，请以管理员身份运行或检查 Base Filtering Engine 服务"),
            ));
        }
        Ok(engine as isize)
    }

    pub(super) fn close_engine(handle_raw: isize) {
        if handle_raw != 0 {
            unsafe {
                let _ = FwpmEngineClose0(handle_raw as HANDLE);
            }
        }
    }

    fn add_sublayer(engine: HANDLE) -> io::Result<()> {
        let mut name = wide("Prism Browser Pro Sublayer");
        let mut desc = wide("Per-profile browser outbound isolation");
        let mut sublayer = FWPM_SUBLAYER0::default();
        sublayer.subLayerKey = sublayer_guid();
        sublayer.displayData = FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: desc.as_mut_ptr(),
        };
        sublayer.weight = 0xFFFF;
        let status = unsafe { FwpmSubLayerAdd0(engine, &sublayer, ptr::null_mut()) };
        if status != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("注册 WFP SubLayer 失败 (status=0x{status:08x})"),
            ));
        }
        Ok(())
    }

    fn resolve_app_ids(paths: &[PathBuf]) -> io::Result<Vec<Vec<u8>>> {
        let mut unique_paths = BTreeSet::new();
        for raw in paths {
            if !raw.is_file() {
                continue;
            }
            let canon = std::fs::canonicalize(raw).unwrap_or_else(|_| raw.clone());
            let clean = strip_verbatim_prefix(&canon);
            unique_paths.insert(clean);
        }
        if unique_paths.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "未找到有效的浏览器可执行文件路径用于生成 WFP AppId",
            ));
        }

        let mut app_ids = Vec::new();
        let mut seen = BTreeSet::new();
        for path in unique_paths {
            let wide_path = wide(&path.to_string_lossy());
            let mut blob_ptr: *mut FWP_BYTE_BLOB = ptr::null_mut();
            let status = unsafe { FwpmGetAppIdFromFileName0(wide_path.as_ptr(), &mut blob_ptr) };
            if status != 0 || blob_ptr.is_null() {
                return Err(io::Error::other(format!(
                    "无法获取 `{}` 的 WFP AppId (status=0x{status:08x})",
                    path.display()
                )));
            }
            let bytes = unsafe {
                let blob = &*blob_ptr;
                let data = std::slice::from_raw_parts(blob.data, blob.size as usize).to_vec();
                FwpmFreeMemory0(&mut blob_ptr as *mut *mut FWP_BYTE_BLOB as *mut *mut c_void);
                data
            };
            if seen.insert(bytes.clone()) {
                app_ids.push(bytes);
            }
        }
        Ok(app_ids)
    }

    fn add_permit_relay_filter(
        engine: HANDLE,
        profile_id: &str,
        app_idx: usize,
        app_id: &[u8],
        relay_port: u16,
    ) -> io::Result<u64> {
        let mut name = wide(&format!("Prism Permit Relay ({profile_id}:{relay_port})"));
        let mut desc = wide("Allow loopback TCP traffic to this profile local relay only");
        let mut app_id_buf = app_id.to_vec();
        let mut app_blob = FWP_BYTE_BLOB {
            size: app_id_buf.len() as u32,
            data: app_id_buf.as_mut_ptr(),
        };
        let mut v4_loopback = FWP_V4_ADDR_AND_MASK {
            addr: 0x7F00_0001u32,
            mask: 0xFFFF_FFFFu32,
        };

        let mut conds = [FWPM_FILTER_CONDITION0::default(); 4];
        conds[0].fieldKey = FWPM_CONDITION_ALE_APP_ID;
        conds[0].matchType = FWP_MATCH_EQUAL;
        conds[0].conditionValue.r#type = FWP_BYTE_BLOB_TYPE;
        conds[0].conditionValue.Anonymous.byteBlob = &mut app_blob;

        conds[1].fieldKey = FWPM_CONDITION_IP_PROTOCOL;
        conds[1].matchType = FWP_MATCH_EQUAL;
        conds[1].conditionValue.r#type = FWP_UINT8;
        conds[1].conditionValue.Anonymous.uint8 = IPPROTO_TCP_U8;

        conds[2].fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
        conds[2].matchType = FWP_MATCH_EQUAL;
        conds[2].conditionValue.r#type = FWP_V4_ADDR_MASK;
        conds[2].conditionValue.Anonymous.v4AddrMask = &mut v4_loopback;

        conds[3].fieldKey = FWPM_CONDITION_IP_REMOTE_PORT;
        conds[3].matchType = FWP_MATCH_EQUAL;
        conds[3].conditionValue.r#type = FWP_UINT16;
        conds[3].conditionValue.Anonymous.uint16 = relay_port;

        let mut filter = FWPM_FILTER0::default();
        filter.filterKey = guid_from_label(&format!(
            "prism:wfp:permit:{profile_id}:{app_idx}:{relay_port}"
        ));
        filter.displayData = FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: desc.as_mut_ptr(),
        };
        filter.layerKey = FWPM_LAYER_ALE_AUTH_CONNECT_V4;
        filter.subLayerKey = sublayer_guid();
        filter.weight.r#type = FWP_UINT8;
        filter.weight.Anonymous.uint8 = WEIGHT_PERMIT;
        filter.numFilterConditions = conds.len() as u32;
        filter.filterCondition = conds.as_mut_ptr();
        filter.action = FWPM_ACTION0 {
            r#type: FWP_ACTION_PERMIT,
            ..Default::default()
        };

        let mut filter_id: u64 = 0;
        let status = unsafe { FwpmFilterAdd0(engine, &filter, ptr::null_mut(), &mut filter_id) };
        if status != 0 {
            return Err(io::Error::other(format!(
                "添加 WFP 回环放行规则失败 (status=0x{status:08x})"
            )));
        }
        Ok(filter_id)
    }

    fn add_block_app_filter(engine: HANDLE, layer: GUID, label: &str, app_id: &[u8]) -> io::Result<u64> {
        let mut name = wide("Prism Block Direct Outbound");
        let mut desc = wide("Block direct non-relay outbound connections from isolated browser");
        let mut app_id_buf = app_id.to_vec();
        let mut app_blob = FWP_BYTE_BLOB {
            size: app_id_buf.len() as u32,
            data: app_id_buf.as_mut_ptr(),
        };
        let mut cond = FWPM_FILTER_CONDITION0::default();
        cond.fieldKey = FWPM_CONDITION_ALE_APP_ID;
        cond.matchType = FWP_MATCH_EQUAL;
        cond.conditionValue.r#type = FWP_BYTE_BLOB_TYPE;
        cond.conditionValue.Anonymous.byteBlob = &mut app_blob;

        let mut filter = FWPM_FILTER0::default();
        filter.filterKey = guid_from_label(label);
        filter.displayData = FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: desc.as_mut_ptr(),
        };
        filter.layerKey = layer;
        filter.subLayerKey = sublayer_guid();
        filter.weight.r#type = FWP_UINT8;
        filter.weight.Anonymous.uint8 = WEIGHT_BLOCK;
        filter.numFilterConditions = 1;
        filter.filterCondition = &mut cond;
        filter.action = FWPM_ACTION0 {
            r#type: FWP_ACTION_BLOCK,
            ..Default::default()
        };

        let mut filter_id: u64 = 0;
        let status = unsafe { FwpmFilterAdd0(engine, &filter, ptr::null_mut(), &mut filter_id) };
        if status != 0 {
            return Err(io::Error::other(format!(
                "添加 WFP 直连阻断规则失败 (status=0x{status:08x})"
            )));
        }
        Ok(filter_id)
    }

    pub(super) fn probe_availability() -> WfpAvailability {
        let priv_info = crate::process::current_process_privilege();
        if !priv_info.elevated {
            return WfpAvailability {
                supported_os: true,
                elevated: false,
                bfe_accessible: false,
                reason: Some(
                    "当前以普通用户权限运行（便携隔离模式）：内核级 Windows WFP 出站阻断需要管理员权限；启用「系统级严格隔离」后若无管理员权限将按 Fail-Closed 拒绝启动。"
                        .into(),
                ),
            };
        }
        match open_dynamic_engine() {
            Ok(h) => {
                close_engine(h);
                WfpAvailability {
                    supported_os: true,
                    elevated: true,
                    bfe_accessible: true,
                    reason: None,
                }
            }
            Err(e) => WfpAvailability {
                supported_os: true,
                elevated: true,
                bfe_accessible: false,
                reason: Some(e.to_string()),
            },
        }
    }

    pub(super) fn register_profile_impl(
        state: &Mutex<WfpState>,
        profile_id: &str,
        app_paths: &[PathBuf],
        allowed_relay_port: u16,
        strict: bool,
    ) -> io::Result<bool> {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());

        if !strict && guard.engine_handle == 0 {
            guard.profiles.insert(
                profile_id.to_string(),
                ProfileEntry {
                    app_paths: app_paths.to_vec(),
                    app_ids: Vec::new(),
                    relay_port: allowed_relay_port,
                    strict: false,
                    permit_filter_ids: Vec::new(),
                },
            );
            return Ok(false);
        }

        let app_ids = resolve_app_ids(app_paths)?;
        if !strict {
            let needs_permit = app_ids.iter().any(|id| guard.strict_app_refs.contains_key(id));
            if !needs_permit {
                guard.profiles.insert(
                    profile_id.to_string(),
                    ProfileEntry {
                        app_paths: app_paths.to_vec(),
                        app_ids,
                        relay_port: allowed_relay_port,
                        strict: false,
                        permit_filter_ids: Vec::new(),
                    },
                );
                return Ok(false);
            }
        }

        let opened_here = guard.engine_handle == 0;
        let engine = if opened_here {
            let h = open_dynamic_engine()?;
            if let Err(e) = add_sublayer(h as HANDLE) {
                close_engine(h);
                return Err(e);
            }
            h
        } else {
            guard.engine_handle
        };
        let engine_h = engine as HANDLE;

        let tx_begin = unsafe { FwpmTransactionBegin0(engine_h, 0) };
        if tx_begin != 0 {
            if opened_here {
                close_engine(engine);
            }
            return Err(io::Error::other(format!(
                "开启 WFP 事务失败 (status=0x{tx_begin:08x})"
            )));
        }

        let mut new_permits = Vec::new();
        let mut newly_blocked: Vec<(Vec<u8>, StrictAppRef)> = Vec::new();
        let mut sibling_permits: Vec<(String, Vec<u64>)> = Vec::new();

        let tx_work: io::Result<()> = (|| {
            for (idx, app_id) in app_ids.iter().enumerate() {
                let permit_id = add_permit_relay_filter(
                    engine_h,
                    profile_id,
                    idx,
                    app_id,
                    allowed_relay_port,
                )?;
                new_permits.push(permit_id);

                if strict && !guard.strict_app_refs.contains_key(app_id)
                    && !newly_blocked.iter().any(|(id, _)| id == app_id)
                {
                    let label_base = format!("prism:wfp:block:{}", hex_tag(app_id));
                    let v4_id = add_block_app_filter(
                        engine_h,
                        FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                        &format!("{label_base}:v4"),
                        app_id,
                    )?;
                    let v6_id = add_block_app_filter(
                        engine_h,
                        FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                        &format!("{label_base}:v6"),
                        app_id,
                    )?;
                    newly_blocked.push((
                        app_id.clone(),
                        StrictAppRef {
                            ref_count: 0,
                            block_v4_id: v4_id,
                            block_v6_id: v6_id,
                        },
                    ));
                }
            }

            if strict && !newly_blocked.is_empty() {
                for (sib_id, sib) in guard.profiles.iter() {
                    if sib.strict {
                        continue;
                    }
                    let sib_app_ids = if sib.app_ids.is_empty() {
                        resolve_app_ids(&sib.app_paths)?
                    } else {
                        sib.app_ids.clone()
                    };
                    let mut added_for_sib = Vec::new();
                    for (idx, (blocked_app_id, _)) in newly_blocked.iter().enumerate() {
                        if sib_app_ids.iter().any(|id| id == blocked_app_id) {
                            let pid = add_permit_relay_filter(
                                engine_h,
                                sib_id,
                                idx + 1000,
                                blocked_app_id,
                                sib.relay_port,
                            )?;
                            added_for_sib.push(pid);
                        }
                    }
                    if !added_for_sib.is_empty() {
                        sibling_permits.push((sib_id.clone(), added_for_sib));
                    }
                }
            }
            Ok(())
        })();

        if let Err(e) = tx_work {
            unsafe {
                let _ = FwpmTransactionAbort0(engine_h);
            }
            if opened_here {
                close_engine(engine);
            }
            return Err(e);
        }

        let commit = unsafe { FwpmTransactionCommit0(engine_h) };
        if commit != 0 {
            unsafe {
                let _ = FwpmTransactionAbort0(engine_h);
            }
            if opened_here {
                close_engine(engine);
            }
            return Err(io::Error::other(format!(
                "提交 WFP 出站过滤策略失败 (status=0x{commit:08x})"
            )));
        }

        guard.engine_handle = engine;
        for (app_id, entry_ref) in newly_blocked {
            guard.strict_app_refs.insert(app_id, entry_ref);
        }
        if strict {
            for app_id in &app_ids {
                if let Some(r) = guard.strict_app_refs.get_mut(app_id) {
                    r.ref_count += 1;
                }
            }
        }
        for (sib_id, ids) in sibling_permits {
            if let Some(sib) = guard.profiles.get_mut(&sib_id) {
                sib.permit_filter_ids.extend(ids);
            }
        }
        guard.profiles.insert(
            profile_id.to_string(),
            ProfileEntry {
                app_paths: app_paths.to_vec(),
                app_ids,
                relay_port: allowed_relay_port,
                strict,
                permit_filter_ids: new_permits,
            },
        );
        Ok(true)
    }

    pub(super) fn unregister_profile_impl(state: &Mutex<WfpState>, profile_id: &str) {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.profiles.remove(profile_id) else {
            return;
        };
        let engine = guard.engine_handle;
        if engine == 0 {
            return;
        }
        let engine_h = engine as HANDLE;

        let mut delete_ids = entry.permit_filter_ids;
        if entry.strict {
            let mut empty_keys = Vec::new();
            for app_id in &entry.app_ids {
                if let Some(r) = guard.strict_app_refs.get_mut(app_id) {
                    r.ref_count = r.ref_count.saturating_sub(1);
                    if r.ref_count == 0 {
                        delete_ids.push(r.block_v4_id);
                        delete_ids.push(r.block_v6_id);
                        empty_keys.push(app_id.clone());
                    }
                }
            }
            for k in empty_keys {
                guard.strict_app_refs.remove(&k);
            }
        }

        if !delete_ids.is_empty() && unsafe { FwpmTransactionBegin0(engine_h, 0) } == 0 {
            for id in delete_ids {
                if id != 0 {
                    unsafe {
                        let _ = FwpmFilterDeleteById0(engine_h, id);
                    }
                }
            }
            let _ = unsafe { FwpmTransactionCommit0(engine_h) };
        }

        if guard.strict_app_refs.is_empty() {
            close_engine(engine);
            guard.engine_handle = 0;
        }
    }

    fn hex_tag(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn portable_mode_registers_without_elevation_and_strict_mode_fails_closed_when_unprivileged() {
        let avail = probe_availability();
        assert!(avail.supported_os);

        let mgr = WfpPolicyManager::new();
        let exe = std::env::current_exe().unwrap();

        // Portable mode never requires elevation and never installs WFP filters by itself.
        let portable_enforced = mgr
            .register_profile("p-portable", std::slice::from_ref(&exe), 50001, false)
            .unwrap();
        assert!(!portable_enforced);
        assert_eq!(mgr.active_strict_count(), 0);

        if !avail.bfe_accessible {
            let err = mgr
                .register_profile("p-strict", std::slice::from_ref(&exe), 50002, true)
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(mgr.active_strict_count(), 0);
            assert!(!mgr.is_profile_wfp_enforced("p-strict"));
        } else {
            let enforced = mgr
                .register_profile("p-strict", std::slice::from_ref(&exe), 50002, true)
                .unwrap();
            assert!(enforced);
            assert_eq!(mgr.active_strict_count(), 1);
            assert!(mgr.is_profile_wfp_enforced("p-strict"));
            // Sibling non-strict profile sharing the same binary gets its loopback permit rule too.
            assert!(mgr.is_profile_wfp_enforced("p-portable"));
            mgr.unregister_profile("p-strict");
            assert_eq!(mgr.active_strict_count(), 0);
        }
        mgr.unregister_profile("p-portable");
    }
}
