// SPDX-License-Identifier: AGPL-3.0-or-later

//! Embedded `sing-box` network gateway supervisor (`mz-net-gateway`).
//!
//! Spawns `mz-net-gateway` on `127.0.0.1:0` with a random 256-bit Bearer token
//! passed via environment variable, binds it to a Windows Job Object so it
//! automatically terminates if the agent exits, and converts local Fury static
//! proxies to `sing-box` outbound JSON for multi-hop (`chain`) routing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use fury_shared::api::{GATEWAY_REQUEST_TIMEOUT, SUBSCRIPTION_PROBE_BATCH_SIZE};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayStatus {
    pub running: bool,
    pub binary_path: Option<String>,
    pub listen_addr: Option<String>,
    pub port: Option<u16>,
    pub active_profiles: usize,
    pub sing_box_version: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Deserialize)]
struct GatewayHealth {
    sing_box_version: String,
    active_profiles: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionUserInfo {
    #[serde(default)]
    pub upload: i64,
    #[serde(default)]
    pub download: i64,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub expire: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayExitProfile {
    pub ip: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub country_code: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub timezone: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    #[serde(default)]
    pub asn: String,
    #[serde(default)]
    pub isp: String,
    #[serde(default)]
    pub ip_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedGatewayNode {
    pub node_uid: String,
    #[serde(default)]
    pub subscription_id: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub outbound: serde_json::Value,
    #[serde(default)]
    pub status: String,
    pub latency_ms: Option<i64>,
    #[serde(default)]
    pub exit_ip: String,
    #[serde(default)]
    pub exit_country: String,
    #[serde(default)]
    pub exit_country_code: String,
    #[serde(default)]
    pub exit_city: String,
    #[serde(default)]
    pub exit_timezone: String,
    #[serde(default)]
    pub udp_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayParseRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_via_outbound: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayParseResponse {
    pub format: String,
    pub nodes: Vec<ParsedGatewayNode>,
    pub user_info: Option<SubscriptionUserInfo>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct GatewayProbeRequest<'a> {
    pub nodes: &'a [ParsedGatewayNode],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayProbeResult {
    pub node_uid: String,
    pub success: bool,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub latency_ms: i64,
    pub exit_profile: Option<GatewayExitProfile>,
    #[serde(default)]
    pub udp_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayProbeResponse {
    pub results: Vec<GatewayProbeResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayBindRequest {
    pub profile_id: String,
    pub mode: String,
    pub primary_outbound: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landing_outbound: Option<serde_json::Value>,
    #[serde(default)]
    pub routing_policy: String,
    #[serde(default)]
    pub bypass_domains: Vec<String>,
    pub block_on_ip_change: bool,
    pub block_on_country_change: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift_interval_sec: Option<u64>,
    #[serde(default)]
    pub skip_initial_probe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayBindResponse {
    pub profile_id: String,
    pub listen_host: String,
    pub listen_port: u16,
    pub username: String,
    pub password: String,
    pub scheme: String,
    pub mode: String,
    pub circuit_state: String,
    pub exit_profile: Option<GatewayExitProfile>,
    #[serde(default)]
    pub udp_supported: bool,
}

impl GatewayBindResponse {
    pub fn window_upstream(&self) -> Result<crate::relay::Upstream> {
        if self.listen_host != "127.0.0.1" || self.listen_port == 0
            || !(1..=255).contains(&self.username.len()) || !(1..=255).contains(&self.password.len())
        {
            bail!("网关返回了无效的窗口代理端点");
        }
        Ok(crate::relay::Upstream::Gateway {
            port: self.listen_port,
            auth: crate::relay::Credentials {
                username: self.username.clone(),
                password: self.password.clone(),
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewaySwitchRequest {
    pub mode: String,
    pub primary_outbound: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landing_outbound: Option<serde_json::Value>,
    #[serde(default)]
    pub routing_policy: String,
    #[serde(default)]
    pub bypass_domains: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_country: Option<String>,
    #[serde(default)]
    pub skip_initial_probe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayProfileSummary {
    pub profile_id: String,
    pub listen_host: String,
    pub listen_port: u16,
    pub mode: String,
    pub circuit_state: String,
    #[serde(default)]
    pub trip_reason: String,
    pub exit_profile: Option<GatewayExitProfile>,
    #[serde(default)]
    pub udp_supported: bool,
    pub bound_at: String,
}

#[derive(Clone)]
struct GatewayClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl GatewayClient {
    fn new(port: u16, token: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(GATEWAY_REQUEST_TIMEOUT)
            .build()?;
        Ok(Self {
            base_url: format!("http://127.0.0.1:{port}"),
            token,
            http,
        })
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .send()
            .await?;
        parse_response(resp).await
    }

    async fn post_json<B: Serialize, T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await?;
        parse_response(resp).await
    }

    async fn delete_json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .delete(format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .send()
            .await?;
        parse_response(resp).await
    }
}

async fn parse_response<T: for<'de> Deserialize<'de>>(resp: reqwest::Response) -> Result<T> {
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(err) = v.get("error").and_then(|x| x.as_str()) {
                bail!("net-gateway HTTP {}: {}", status.as_u16(), err);
            }
        }
        bail!("net-gateway HTTP {}: {}", status.as_u16(), text);
    }
    serde_json::from_str(&text)
        .with_context(|| format!("decode net-gateway response: {text}"))
}

#[cfg(windows)]
struct GatewayJobGuard(isize);

#[cfg(windows)]
impl Drop for GatewayJobGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
            }
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn assign_kill_on_close_job(pid: u32) -> Option<GatewayJobGuard> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            CloseHandle(job);
            return None;
        }
        let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if proc.is_null() {
            CloseHandle(job);
            return None;
        }
        let ok = AssignProcessToJobObject(job, proc) != 0;
        CloseHandle(proc);
        if !ok {
            CloseHandle(job);
            return None;
        }
        Some(GatewayJobGuard(job as isize))
    }
}

struct GatewayState {
    child: Option<Child>,
    #[cfg(windows)]
    job: Option<GatewayJobGuard>,
    port: Option<u16>,
    token: Option<String>,
    binary_path: Option<String>,
    last_error: Option<String>,
}

pub struct NetGatewayManager {
    state: Arc<Mutex<GatewayState>>,
    client_proxy: Mutex<Option<(String, serde_json::Value, GatewayBindResponse)>>,
}

impl NetGatewayManager {
    pub fn new() -> Self {
        Self {
            client_proxy: Mutex::new(None),
            state: Arc::new(Mutex::new(GatewayState {
                child: None,
                #[cfg(windows)]
                job: None,
                port: None,
                token: None,
                binary_path: None,
                last_error: None,
            })),
        }
    }

    pub fn resolve_binary_path() -> Option<PathBuf> {
        let exe_name = if cfg!(windows) {
            "mz-net-gateway.exe"
        } else {
            "mz-net-gateway"
        };
        let mut candidates = Vec::new();
        if let Some(custom) = std::env::var_os("MZ_NET_GATEWAY_BIN") {
            candidates.push(PathBuf::from(custom));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(exe_name));
                candidates.push(dir.join("binaries").join(exe_name));
                candidates.push(dir.join("resources").join(exe_name));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("services").join("net-gateway").join("bin").join(exe_name));
            candidates.push(cwd.join("desktop").join("src-tauri").join("binaries").join(exe_name));
        }
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("services")
                .join("net-gateway")
                .join("bin")
                .join(exe_name),
        );
        candidates.into_iter().find(|p| p.is_file())
    }

    async fn ensure_client(&self) -> Result<GatewayClient> {
        let mut guard = self.state.lock().await;
        if let Some(child) = guard.child.as_mut() {
            match child.try_wait() {
                Ok(None) => {
                    if let (Some(port), Some(token)) = (guard.port, guard.token.clone()) {
                        return GatewayClient::new(port, token);
                    }
                }
                Ok(Some(status)) => {
                    guard.last_error = Some(format!("mz-net-gateway 意外退出: {status}"));
                    guard.child = None;
                    #[cfg(windows)]
                    {
                        guard.job = None;
                    }
                    guard.port = None;
                }
                Err(err) => {
                    guard.last_error = Some(format!("检查 mz-net-gateway 状态失败: {err}"));
                    guard.child = None;
                    #[cfg(windows)]
                    {
                        guard.job = None;
                    }
                    guard.port = None;
                }
            }
        }

        let bin = Self::resolve_binary_path().ok_or_else(|| {
            let msg = "未找到 mz-net-gateway 可执行文件，请确保 services/net-gateway/bin/mz-net-gateway.exe 存在".to_string();
            guard.last_error = Some(msg.clone());
            anyhow::anyhow!(msg)
        })?;

        let mut token_bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut token_bytes);
        let token = hex::encode(token_bytes);

        let mut cmd = Command::new(&bin);
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            cmd.env_remove(var);
        }
        cmd.args(["--listen", "127.0.0.1:0", "--token-env", "MZ_GATEWAY_TOKEN"])
            .env("MZ_GATEWAY_TOKEN", &token)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            let msg = format!("启动 mz-net-gateway 失败 ({}): {e}", bin.display());
            guard.last_error = Some(msg.clone());
            anyhow::anyhow!(msg)
        })?;

        #[cfg(windows)]
        let job_guard = child.id().and_then(assign_kill_on_close_job);

        let stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                let _ = child.start_kill();
                bail!("net-gateway stdout 不可用");
            }
        };

        let port = match read_ready_port(stdout).await {
            Ok(p) => p,
            Err(err) => {
                let _ = child.start_kill();
                guard.last_error = Some(err.to_string());
                return Err(err);
            }
        };

        let client = GatewayClient::new(port, token.clone())?;
        guard.binary_path = Some(bin.to_string_lossy().to_string());
        guard.port = Some(port);
        guard.token = Some(token);
        guard.child = Some(child);
        #[cfg(windows)]
        {
            guard.job = job_guard;
        }
        guard.last_error = None;
        tracing::info!(port, binary = %bin.display(), "sing-box net-gateway ready");
        Ok(client)
    }

    async fn existing_client(&self) -> Option<GatewayClient> {
        let mut guard = self.state.lock().await;
        let running = guard
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !running {
            return None;
        }
        match (guard.port, guard.token.as_ref()) {
            (Some(port), Some(token)) => GatewayClient::new(port, token.clone()).ok(),
            _ => None,
        }
    }

    pub async fn status(&self) -> GatewayStatus {
        let mut guard = self.state.lock().await;
        let running = guard
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        let (active_profiles, sing_box_version) = if running {
            if let (Some(port), Some(token)) = (guard.port, guard.token.as_ref()) {
                match GatewayClient::new(port, token.clone()) {
                    Ok(client) => match client.get_json::<GatewayHealth>("/v1/health").await {
                        Ok(h) => (h.active_profiles, Some(h.sing_box_version)),
                        Err(_) => (0, None),
                    },
                    Err(_) => (0, None),
                }
            } else {
                (0, None)
            }
        } else {
            (0, None)
        };
        GatewayStatus {
            running,
            binary_path: guard
                .binary_path
                .clone()
                .or_else(|| Self::resolve_binary_path().map(|p| p.to_string_lossy().to_string())),
            listen_addr: guard.port.map(|p| format!("127.0.0.1:{p}")),
            port: guard.port,
            active_profiles,
            sing_box_version,
            last_error: guard.last_error.clone(),
        }
    }

    pub async fn start_and_status(&self) -> Result<GatewayStatus> {
        let _ = self.ensure_client().await?;
        Ok(self.status().await)
    }

    pub async fn stop(&self) -> Result<GatewayStatus> {
        let current = self.status().await;
        if current.running && current.active_profiles > 0 {
            bail!(
                "当前有 {} 个浏览器窗口正在通过 sing-box 网关运行，请先关闭窗口后再停止网关",
                current.active_profiles
            );
        }
        let mut guard = self.state.lock().await;
        if let Some(mut child) = guard.child.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        #[cfg(windows)]
        {
            guard.job = None;
        }
        guard.port = None;
        guard.token = None;
        guard.last_error = None;
        drop(guard);
        Ok(self.status().await)
    }

    pub async fn parse_subscription(&self, req: &GatewayParseRequest) -> Result<GatewayParseResponse> {
        self.ensure_client()
            .await?
            .post_json("/v1/subscriptions/parse", req)
            .await
    }

    pub async fn client_proxy_binding(&self, outbound: serde_json::Value) -> Result<GatewayBindResponse> {
        let mut cached = self.client_proxy.lock().await;
        let client = self.ensure_client().await?;
        if let Some((token, current, bound)) = cached.as_ref() {
            if token == &client.token && current == &outbound {
                return Ok(bound.clone());
            }
        }
        *cached = None;
        let bound: GatewayBindResponse = client
            .post_json("/v1/client-proxy", &serde_json::json!({ "outbound": outbound }))
            .await?;
        if bound.listen_host != "127.0.0.1"
            || bound.listen_port == 0
            || bound.username.is_empty()
            || bound.password.is_empty()
        {
            bail!("内置代理返回了无效的本地端点");
        }
        *cached = Some((client.token, outbound, bound.clone()));
        Ok(bound)
    }

    pub async fn client_proxy_url(&self, outbound: serde_json::Value) -> Result<reqwest::Url> {
        let bound = self.client_proxy_binding(outbound).await?;
        let mut url = reqwest::Url::parse(&format!("http://127.0.0.1:{}", bound.listen_port))?;
        url.set_username(&bound.username)
            .map_err(|_| anyhow::anyhow!("无效的内置代理用户名"))?;
        url.set_password(Some(&bound.password))
            .map_err(|_| anyhow::anyhow!("无效的内置代理密码"))?;
        Ok(url)
    }

    pub async fn clear_client_proxy(&self) {
        let mut cached = self.client_proxy.lock().await;
        *cached = None;
        if let Some(client) = self.existing_client().await {
            let _ = client.delete_json::<serde_json::Value>("/v1/client-proxy").await;
        }
    }

    pub async fn probe_nodes(&self, req: &GatewayProbeRequest<'_>) -> Result<GatewayProbeResponse> {
        let client = self.ensure_client().await?;
        let mut results = Vec::with_capacity(req.nodes.len());
        for nodes in req.nodes.chunks(SUBSCRIPTION_PROBE_BATCH_SIZE) {
            let batch = GatewayProbeRequest { nodes, ..*req };
            let response: GatewayProbeResponse = client.post_json("/v1/nodes/probe", &batch).await?;
            results.extend(response.results);
        }
        Ok(GatewayProbeResponse { results })
    }

    pub async fn bind_profile(
        &self,
        profile_id: &str,
        req: &GatewayBindRequest,
    ) -> Result<GatewayBindResponse> {
        self.ensure_client()
            .await?
            .post_json(&format!("/v1/profiles/{profile_id}/bind"), req)
            .await
    }

    pub async fn switch_profile(
        &self,
        profile_id: &str,
        req: &GatewaySwitchRequest,
    ) -> Result<GatewayBindResponse> {
        self.ensure_client()
            .await?
            .post_json(&format!("/v1/profiles/{profile_id}/switch"), req)
            .await
    }

    pub async fn unbind_profile_if_running(&self, profile_id: &str) {
        if let Some(client) = self.existing_client().await {
            let _ = client
                .delete_json::<serde_json::Value>(&format!("/v1/profiles/{profile_id}/unbind"))
                .await;
        }
    }

    pub async fn trip_profile(&self, profile_id: &str, reason: &str) -> Result<serde_json::Value> {
        self.ensure_client()
            .await?
            .post_json(
                &format!("/v1/profiles/{profile_id}/trip"),
                &HashMap::from([("reason", reason)]),
            )
            .await
    }

    pub async fn reset_profile(&self, profile_id: &str) -> Result<GatewayBindResponse> {
        self.ensure_client()
            .await?
            .post_json(&format!("/v1/profiles/{profile_id}/reset"), &serde_json::json!({}))
            .await
    }

    pub async fn list_active_profiles(&self) -> Result<Vec<GatewayProfileSummary>> {
        #[derive(Deserialize)]
        struct Resp {
            profiles: Vec<GatewayProfileSummary>,
        }
        let resp: Resp = self.ensure_client().await?.get_json("/v1/profiles").await?;
        Ok(resp.profiles)
    }
}

async fn read_ready_port(stdout: tokio::process::ChildStdout) -> Result<u16> {
    let mut lines = BufReader::new(stdout).lines();
    let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .map_err(|_| anyhow::anyhow!("mz-net-gateway 启动超时（10 秒内未返回监听端口）"))??
        .ok_or_else(|| anyhow::anyhow!("mz-net-gateway 未输出就绪端口便已退出"))?;

    let v: serde_json::Value = serde_json::from_str(&line)
        .with_context(|| format!("解析 mz-net-gateway 就绪行失败: {line}"))?;
    let listen = v
        .get("listen")
        .and_then(|x| x.as_str())
        .ok_or_else(|| anyhow::anyhow!("mz-net-gateway 缺少 listen 字段: {line}"))?;
    let port_str = listen
        .rsplit(':')
        .next()
        .ok_or_else(|| anyhow::anyhow!("无效 listen 地址: {listen}"))?;
    let port: u16 = port_str.parse()?;
    Ok(port)
}

/// Converts a stored Fury static proxy row (`http` / `https` / `socks5`) into a
/// `sing-box` outbound JSON object usable as the landing exit in `chain` mode.
pub fn fury_proxy_to_singbox_outbound(p: &crate::store::Proxy) -> Result<serde_json::Value> {
    let kind = p.kind.trim().to_ascii_lowercase();
    let mut obj = match kind.as_str() {
        "socks5" => serde_json::json!({
            "type": "socks",
            "tag": "landing",
            "server": p.host,
            "server_port": p.port,
            "version": "5",
        }),
        "http" => serde_json::json!({
            "type": "http",
            "tag": "landing",
            "server": p.host,
            "server_port": p.port,
        }),
        "https" => serde_json::json!({
            "type": "http",
            "tag": "landing",
            "server": p.host,
            "server_port": p.port,
            "tls": { "enabled": true },
        }),
        other => bail!("链式代理落地出口暂不支持协议 `{other}`（支持 http / https / socks5，WireGuard 请直接作为独立代理使用）"),
    };
    if let Some(map) = obj.as_object_mut() {
        if let Some(u) = p.username.as_deref().filter(|s| !s.is_empty()) {
            map.insert("username".into(), serde_json::json!(u));
        }
        if let Some(pw) = p.password.as_deref().filter(|s| !s.is_empty()) {
            map.insert("password".into(), serde_json::json!(pw));
        }
    }
    Ok(obj)
}
