// SPDX-License-Identifier: AGPL-3.0-or-later

//! Client-level proxy routing, OS system proxy detection, IP query channel
//! configuration, and embedded sing-box auto-start preferences.
//!
//! Deliberately separate from per-profile isolation routing:
//! - Business browser profiles always go through their dedicated `relay` / `sing-box`
//!   endpoint and never inherit host proxy environment variables.
//! - The desktop client itself (server sync, update checks, kernel/core/GeoDB
//!   downloads, airport subscription fetches, and non-proxied IP lookups) honors
//!   [`ClientNetworkSettings`], defaulting to `"system"` proxy so users in
//!   mainland China or behind corporate proxies work out of the box.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

fn default_network_mode() -> String {
    "system".to_string()
}

fn default_proxy_kind() -> String {
    "http".to_string()
}

fn default_ip_channel() -> String {
    "auto".to_string()
}

fn default_yes() -> bool {
    true
}

fn default_bypass_domains() -> Vec<String> {
    vec!["localhost".to_string(), "127.0.0.1".to_string()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientNetworkSettings {
    /// `"system"` (default) | `"direct"` | `"custom"` | `"builtin"`
    #[serde(default = "default_network_mode")]
    pub network_mode: String,
    #[serde(default)]
    pub builtin_node_id: Option<String>,
    /// Force HTTP/1.1 instead of HTTP/2 negotiation when system proxies misbehave.
    #[serde(default)]
    pub compat_mode: bool,
    /// `"http"` | `"https"` | `"socks5"`
    #[serde(default = "default_proxy_kind")]
    pub custom_proxy_kind: String,
    #[serde(default)]
    pub custom_proxy_host: String,
    #[serde(default)]
    pub custom_proxy_port: u16,
    #[serde(default)]
    pub custom_proxy_username: String,
    #[serde(default)]
    pub custom_proxy_password: String,
    /// Auto-probe proxy exit IP when opening/selecting proxies in ProfileDialog.
    #[serde(default = "default_yes")]
    pub auto_check_proxy_ip: bool,
    /// `"auto"` | `"ipwho"` | `"ipinfo"` | `"ipapi"` | `"ipapico"` | `"custom"`
    #[serde(default = "default_ip_channel")]
    pub ip_check_channel: String,
    #[serde(default)]
    pub ip_check_custom_url: String,
    /// Domains / patterns exempted from the client proxy (always local direct).
    #[serde(default = "default_bypass_domains")]
    pub bypass_domains: Vec<String>,
    /// Start embedded `mz-net-gateway` (sing-box) automatically when agent/UI launches.
    #[serde(default = "default_yes")]
    pub gateway_auto_start: bool,
    /// Require Windows Filtering Platform (WFP) OS-level outbound block + loopback relay allowlist.
    #[serde(default)]
    pub strict_system_isolation: bool,
}

impl Default for ClientNetworkSettings {
    fn default() -> Self {
        Self {
            network_mode: default_network_mode(),
            builtin_node_id: None,
            compat_mode: false,
            custom_proxy_kind: default_proxy_kind(),
            custom_proxy_host: String::new(),
            custom_proxy_port: 0,
            custom_proxy_username: String::new(),
            custom_proxy_password: String::new(),
            auto_check_proxy_ip: true,
            ip_check_channel: default_ip_channel(),
            ip_check_custom_url: String::new(),
            bypass_domains: default_bypass_domains(),
            gateway_auto_start: true,
            strict_system_isolation: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxyInfo {
    pub enabled: bool,
    pub source: String,
    pub proxy_url: Option<String>,
    pub raw_server: Option<String>,
    pub bypass_list: Vec<String>,
    pub reachable: Option<bool>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalNetworkCheckResult {
    pub ok: bool,
    pub mode: String,
    pub proxy_used: Option<String>,
    pub channel: String,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub org: Option<String>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyNetworkCheckResult {
    pub ok: bool,
    pub mode: String,
    pub proxy_used: Option<String>,
    pub source: Option<String>,
    pub reachable: Option<bool>,
    pub tcp_latency_ms: Option<u64>,
    pub channel: String,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub org: Option<String>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    pub system_proxy: Option<SystemProxyInfo>,
}

static SETTINGS_CACHE: OnceLock<RwLock<Option<(PathBuf, ClientNetworkSettings)>>> = OnceLock::new();

fn cache() -> &'static RwLock<Option<(PathBuf, ClientNetworkSettings)>> {
    SETTINGS_CACHE.get_or_init(|| RwLock::new(None))
}

pub fn load() -> ClientNetworkSettings {
    let path = crate::paths::client_network_file();
    match std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<ClientNetworkSettings>(&raw).ok())
    {
        Some(mut s) => {
            normalize_in_place(&mut s);
            s
        }
        None => ClientNetworkSettings::default(),
    }
}

pub fn current() -> ClientNetworkSettings {
    let path = crate::paths::client_network_file();
    {
        let guard = cache().read().unwrap_or_else(|p| p.into_inner());
        if let Some((cached_path, cached)) = guard.as_ref() {
            if cached_path == &path {
                return cached.clone();
            }
        }
    }
    let loaded = load();
    {
        let mut guard = cache().write().unwrap_or_else(|p| p.into_inner());
        *guard = Some((path, loaded.clone()));
    }
    loaded
}

fn normalize_in_place(s: &mut ClientNetworkSettings) {
    s.network_mode = match s.network_mode.trim().to_ascii_lowercase().as_str() {
        "direct" => "direct".to_string(),
        "custom" => "custom".to_string(),
        "builtin" => "builtin".to_string(),
        _ => "system".to_string(),
    };
    s.builtin_node_id = s.builtin_node_id.take().map(|id| id.trim().to_string()).filter(|id| !id.is_empty());
    s.custom_proxy_kind = match s.custom_proxy_kind.trim().to_ascii_lowercase().as_str() {
        "https" => "https".to_string(),
        "socks5" | "socks" | "socks5h" => "socks5".to_string(),
        _ => "http".to_string(),
    };
    s.custom_proxy_host = s.custom_proxy_host.trim().to_string();
    s.custom_proxy_username = s.custom_proxy_username.trim().to_string();
    s.ip_check_channel = match s.ip_check_channel.trim().to_ascii_lowercase().as_str() {
        "ipwho" | "ipwho.is" => "ipwho".to_string(),
        "ipinfo" | "ipinfo.io" => "ipinfo".to_string(),
        "ipapi" | "ip-api" => "ipapi".to_string(),
        "ipapico" | "ipapi.co" => "ipapico".to_string(),
        "custom" => "custom".to_string(),
        _ => "auto".to_string(),
    };
    s.ip_check_custom_url = s.ip_check_custom_url.trim().to_string();

    let mut seen = HashSet::new();
    let mut cleaned = Vec::with_capacity(s.bypass_domains.len());
    for raw in &s.bypass_domains {
        for part in raw.split(|c| c == ',' || c == ';' || c == '\n' || c == '\r') {
            let item = part.trim().to_string();
            if item.is_empty() {
                continue;
            }
            let key = item.to_ascii_lowercase();
            if seen.insert(key) {
                cleaned.push(item);
            }
        }
    }
    s.bypass_domains = cleaned;
}

pub fn save(input: &ClientNetworkSettings) -> Result<ClientNetworkSettings> {
    let mut s = input.clone();
    normalize_in_place(&mut s);

    if s.network_mode == "builtin" && s.builtin_node_id.is_none() {
        bail!("请选择软件使用的内置代理节点");
    }
    if s.network_mode == "custom" {
        if s.custom_proxy_host.is_empty() {
            bail!("自定义代理模式下请填写代理服务器地址");
        }
        if s.custom_proxy_port == 0 {
            bail!("自定义代理模式下请填写有效的代理端口 (1-65535)");
        }
    } else if s.network_mode != "builtin" && !s.custom_proxy_host.is_empty() && s.custom_proxy_port == 0 {
        bail!("自定义代理端口无效 (1-65535)");
    }

    if s.ip_check_channel == "custom" {
        let u = s.ip_check_custom_url.as_str();
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            bail!("自定义 IP 查询接口必须以 http:// 或 https:// 开头");
        }
    }

    let path = crate::paths::client_network_file();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&s)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("rename {}", path.display()))?;

    let mut guard = cache().write().unwrap_or_else(|p| p.into_inner());
    *guard = Some((path, s.clone()));
    Ok(s)
}

pub fn resolve_ip_check_endpoints(s: &ClientNetworkSettings) -> Vec<String> {
    const IPAPI_URL: &str = "http://ip-api.com/json/?fields=status,message,country,countryCode,regionName,city,lat,lon,timezone,isp,org,as,query";
    match s.ip_check_channel.as_str() {
        "ipwho" => vec!["https://ipwho.is/".to_string()],
        "ipinfo" => vec!["https://ipinfo.io/json".to_string()],
        "ipapi" => vec![IPAPI_URL.to_string()],
        "ipapico" => vec!["https://ipapi.co/json/".to_string()],
        "custom" => {
            if s.ip_check_custom_url.starts_with("http://")
                || s.ip_check_custom_url.starts_with("https://")
            {
                vec![s.ip_check_custom_url.clone()]
            } else {
                vec!["https://ipwho.is/".to_string()]
            }
        }
        _ => vec![
            "https://ipwho.is/".to_string(),
            "https://ipinfo.io/json".to_string(),
            IPAPI_URL.to_string(),
        ],
    }
}

pub fn primary_probe_url(s: &ClientNetworkSettings) -> String {
    resolve_ip_check_endpoints(s)
        .into_iter()
        .next()
        .unwrap_or_else(|| "https://ipwho.is/".to_string())
}

/// Parses Windows Registry `ProxyServer` strings into a canonical proxy URL.
///
/// Accepts bare `"127.0.0.1:7890"`, explicit scheme `"socks5://127.0.0.1:7891"`,
/// or per-protocol lists `"http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891"`.
pub fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('=') {
        let mut http_ep: Option<&str> = None;
        let mut https_ep: Option<&str> = None;
        let mut socks_ep: Option<&str> = None;
        for part in trimmed.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            if let Some((proto, addr)) = part.split_once('=') {
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                match proto.trim().to_ascii_lowercase().as_str() {
                    "https" => https_ep = Some(addr),
                    "http" => http_ep = Some(addr),
                    "socks" | "socks5" => socks_ep = Some(addr),
                    _ => {}
                }
            }
        }
        if let Some(a) = https_ep.or(http_ep) {
            return Some(if a.contains("://") {
                a.to_string()
            } else {
                format!("http://{a}")
            });
        }
        if let Some(a) = socks_ep {
            return Some(if a.contains("://") {
                a.to_string()
            } else {
                format!("socks5h://{a}")
            });
        }
        return None;
    }

    if trimmed.contains("://") {
        if let Some(rest) = trimmed.strip_prefix("socks5://") {
            return Some(format!("socks5h://{rest}"));
        }
        if let Some(rest) = trimmed.strip_prefix("socks://") {
            return Some(format!("socks5h://{rest}"));
        }
        return Some(trimmed.to_string());
    }
    Some(format!("http://{trimmed}"))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn read_windows_registry_proxy() -> Option<(bool, Option<String>, Vec<String>)> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_EXPAND_SZ, REG_SZ,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn query_dword(hkey: HKEY, name: &str) -> Option<u32> {
        let wname = to_wide(name);
        let mut kind = 0u32;
        let mut data = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            std::ptr::null(),
            &mut kind,
            (&mut data as *mut u32).cast::<u8>(),
            &mut len,
        );
        if rc == ERROR_SUCCESS && kind == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }

    unsafe fn query_string(hkey: HKEY, name: &str) -> Option<String> {
        let wname = to_wide(name);
        let mut kind = 0u32;
        let mut len = 0u32;
        let rc = RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut len,
        );
        if rc != ERROR_SUCCESS || len == 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        let mut actual_len = (buf.len() * 2) as u32;
        let rc2 = RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &mut actual_len,
        );
        if rc2 != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]).trim().to_string())
    }

    unsafe {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != ERROR_SUCCESS
        {
            return None;
        }
        let enable = query_dword(hkey, "ProxyEnable").unwrap_or(0) != 0;
        let server = query_string(hkey, "ProxyServer").filter(|s| !s.is_empty());
        let override_raw = query_string(hkey, "ProxyOverride").unwrap_or_default();
        let _ = RegCloseKey(hkey);

        let bypass_list = override_raw
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        Some((enable, server, bypass_list))
    }
}

pub fn detect_system_proxy() -> SystemProxyInfo {
    #[cfg(windows)]
    if let Some((enabled, raw_server, bypass_list)) = read_windows_registry_proxy() {
        if enabled {
            if let Some(raw) = raw_server.clone() {
                if let Some(url) = parse_windows_proxy_server(&raw) {
                    return SystemProxyInfo {
                        enabled: true,
                        source: "windows_registry".to_string(),
                        proxy_url: Some(url),
                        raw_server: Some(raw),
                        bypass_list,
                        reachable: None,
                        latency_ms: None,
                        error: None,
                    };
                }
            }
        }
    }

    for var in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        if let Ok(val) = std::env::var(var) {
            if let Some(url) = parse_windows_proxy_server(&val) {
                let no_proxy = std::env::var("NO_PROXY")
                    .or_else(|_| std::env::var("no_proxy"))
                    .unwrap_or_default();
                let bypass_list = no_proxy
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                return SystemProxyInfo {
                    enabled: true,
                    source: format!("env:{var}"),
                    proxy_url: Some(url),
                    raw_server: Some(val),
                    bypass_list,
                    reachable: None,
                    latency_ms: None,
                    error: None,
                };
            }
        }
    }

    SystemProxyInfo {
        enabled: false,
        source: if cfg!(windows) {
            "windows_registry".to_string()
        } else {
            "env".to_string()
        },
        proxy_url: None,
        raw_server: None,
        bypass_list: Vec::new(),
        reachable: None,
        latency_ms: None,
        error: None,
    }
}

pub async fn check_system_proxy() -> SystemProxyInfo {
    let mut info = detect_system_proxy();
    let Some(proxy_url) = info.proxy_url.clone() else {
        return info;
    };
    let parsed = match reqwest::Url::parse(&proxy_url) {
        Ok(u) => u,
        Err(e) => {
            info.reachable = Some(false);
            info.error = Some(format!("系统代理地址解析失败: {e}"));
            return info;
        }
    };
    let Some(host) = parsed.host_str().map(ToString::to_string) else {
        info.reachable = Some(false);
        info.error = Some("系统代理缺少主机名".to_string());
        return info;
    };
    let port = parsed.port_or_known_default().unwrap_or(8080);

    let start = Instant::now();
    match tokio::time::timeout(
        Duration::from_secs(4),
        tokio::net::TcpStream::connect((host.as_str(), port)),
    )
    .await
    {
        Ok(Ok(_stream)) => {
            info.reachable = Some(true);
            info.latency_ms = Some(start.elapsed().as_millis() as u64);
        }
        Ok(Err(e)) => {
            info.reachable = Some(false);
            info.error = Some(format!("代理端口 {host}:{port} 无法连接: {e}"));
        }
        Err(_) => {
            info.reachable = Some(false);
            info.error = Some(format!("连接代理端口 {host}:{port} 超时"));
        }
    }
    info
}

pub fn domain_matches_bypass(host: &str, patterns: &[String]) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    if h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "[::1]" {
        return true;
    }
    for raw in patterns {
        let p = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        if p == "<local>" {
            if !h.contains('.') {
                return true;
            }
            continue;
        }
        if let Some(prefix) = p.strip_suffix('*') {
            if h.starts_with(prefix) {
                return true;
            }
            continue;
        }
        let suffix = p.trim_start_matches('*').trim_start_matches('.');
        if !suffix.is_empty() && (h == suffix || h.ends_with(&format!(".{suffix}"))) {
            return true;
        }
    }
    false
}

pub fn effective_proxy_url(s: &ClientNetworkSettings) -> Option<String> {
    match s.network_mode.as_str() {
        "direct" | "builtin" => None,
        "custom" => {
            let host = s.custom_proxy_host.trim();
            if host.is_empty() || s.custom_proxy_port == 0 {
                return None;
            }
            let scheme = match s.custom_proxy_kind.as_str() {
                "https" => "https",
                "socks5" => "socks5h",
                _ => "http",
            };
            let host_fmt = if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]")
            } else {
                host.to_string()
            };
            let mut url = reqwest::Url::parse(&format!("{scheme}://{host_fmt}:{}", s.custom_proxy_port)).ok()?;
            if !s.custom_proxy_username.is_empty() {
                let _ = url.set_username(&s.custom_proxy_username);
                if !s.custom_proxy_password.is_empty() {
                    let _ = url.set_password(Some(&s.custom_proxy_password));
                }
            }
            Some(url.to_string())
        }
        _ => detect_system_proxy().proxy_url,
    }
}

pub struct ClientWindowUpstream {
    pub upstream: crate::relay::Upstream,
    pub mode: String,
    pub fingerprint: String,
    pub proxy_display: Option<String>,
}

/// Parses a software-level proxy URL (system or custom) into a relay `Upstream`.
pub fn parse_client_proxy_url(proxy_url: &str) -> Result<crate::relay::Upstream> {
    let trimmed = proxy_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("软件代理地址为空");
    }
    if let Ok(parsed) = reqwest::Url::parse(trimmed) {
        let scheme = parsed.scheme().to_ascii_lowercase();
        let host = parsed
            .host_str()
            .filter(|h| !h.is_empty())
            .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
            .context("软件代理地址缺少主机名")?;
        let port = parsed
            .port_or_known_default()
            .context("软件代理地址缺少端口")?;
        let auth = if !parsed.username().is_empty() || parsed.password().is_some() {
            Some(crate::relay::Credentials {
                username: parsed.username().to_string(),
                password: parsed.password().unwrap_or_default().to_string(),
            })
        } else {
            None
        };
        return match scheme.as_str() {
            "http" => Ok(crate::relay::Upstream::Http {
                host,
                port,
                auth,
                tls: false,
            }),
            "https" => Ok(crate::relay::Upstream::Http {
                host,
                port,
                auth,
                tls: true,
            }),
            "socks5" | "socks5h" | "socks" => Ok(crate::relay::Upstream::Socks5 {
                host,
                port,
                auth,
            }),
            other => bail!("不支持的软件代理协议: {other}"),
        };
    }
    crate::parse_upstream(trimmed)
}

/// Resolves the window upstream when a profile opts into using the software's own
/// network environment (`allow_no_proxy = true` and no per-profile proxy/gateway).
pub async fn resolve_window_upstream_with(
    settings: &ClientNetworkSettings,
    store: &crate::store::Store,
    net_gateway: &crate::net_gateway::NetGatewayManager,
    system_proxy: SystemProxyInfo,
) -> Result<ClientWindowUpstream> {
    let mut cfg = settings.clone();
    normalize_in_place(&mut cfg);

    match cfg.network_mode.as_str() {
        "direct" => Ok(ClientWindowUpstream {
            upstream: crate::relay::Upstream::Direct,
            mode: "direct".to_string(),
            fingerprint: "client_net:direct".to_string(),
            proxy_display: None,
        }),
        "custom" => {
            let host = cfg.custom_proxy_host.trim().to_string();
            let port = cfg.custom_proxy_port;
            if host.is_empty() || port == 0 {
                bail!("软件网络已设为「自定义代理」，但尚未配置有效的代理服务器地址与端口，请在「设置 → 网络设置」中完善配置");
            }
            let auth = if !cfg.custom_proxy_username.is_empty() || !cfg.custom_proxy_password.is_empty() {
                Some(crate::relay::Credentials {
                    username: cfg.custom_proxy_username.clone(),
                    password: cfg.custom_proxy_password.clone(),
                })
            } else {
                None
            };
            let kind = cfg.custom_proxy_kind.as_str();
            let upstream = match kind {
                "socks5" => crate::relay::Upstream::Socks5 {
                    host: host.clone(),
                    port,
                    auth,
                },
                "https" => crate::relay::Upstream::Http {
                    host: host.clone(),
                    port,
                    auth,
                    tls: true,
                },
                _ => crate::relay::Upstream::Http {
                    host: host.clone(),
                    port,
                    auth,
                    tls: false,
                },
            };
            let display = format!("{kind}://{host}:{port}");
            Ok(ClientWindowUpstream {
                upstream,
                mode: "custom".to_string(),
                fingerprint: format!("client_net:custom:{display}"),
                proxy_display: Some(display),
            })
        }
        "builtin" => {
            let id = cfg
                .builtin_node_id
                .as_deref()
                .context("软件网络已设为「内置代理节点」，但尚未选择节点，请在「设置 → 网络设置」中选择节点")?;
            let node = store
                .subscription_node(id)
                .await?
                .filter(|node| !node.is_orphaned)
                .context("软件内置代理节点已失效或被删除，请在「设置 → 网络设置」中重新选择")?;
            let outbound: serde_json::Value =
                serde_json::from_str(&node.outbound_json).context("软件内置代理节点配置无效")?;
            let bound = net_gateway.client_proxy_binding(outbound).await?;
            let upstream = bound.window_upstream()?;
            Ok(ClientWindowUpstream {
                upstream,
                mode: "builtin".to_string(),
                fingerprint: format!("client_net:builtin:{id}"),
                proxy_display: Some(format!("{} ({})", node.name, node.protocol)),
            })
        }
        _ => {
            if system_proxy.enabled {
                if let Some(proxy_url) = system_proxy.proxy_url {
                    let display = masked_proxy_display(&proxy_url);
                    let upstream = parse_client_proxy_url(&proxy_url)?;
                    return Ok(ClientWindowUpstream {
                        upstream,
                        mode: "system".to_string(),
                        fingerprint: format!("client_net:system:{display}"),
                        proxy_display: Some(display),
                    });
                }
            }
            Ok(ClientWindowUpstream {
                upstream: crate::relay::Upstream::Direct,
                mode: "system".to_string(),
                fingerprint: "client_net:system:direct".to_string(),
                proxy_display: None,
            })
        }
    }
}

/// Resolves the window upstream using the live host/env system proxy detection.
pub async fn resolve_window_upstream(
    settings: &ClientNetworkSettings,
    store: &crate::store::Store,
    net_gateway: &crate::net_gateway::NetGatewayManager,
) -> Result<ClientWindowUpstream> {
    let sys = detect_system_proxy();
    resolve_window_upstream_with(settings, store, net_gateway, sys).await
}

pub fn masked_proxy_display(proxy_url: &str) -> String {
    match reqwest::Url::parse(proxy_url) {
        Ok(mut u) => {
            if !u.username().is_empty() {
                let _ = u.set_password(None);
            }
            u.to_string()
        }
        Err(_) => proxy_url.to_string(),
    }
}

struct ClientGateway {
    store: crate::store::Store,
    manager: std::sync::Weak<crate::net_gateway::NetGatewayManager>,
}

static CLIENT_GATEWAY: OnceLock<ClientGateway> = OnceLock::new();
pub(crate) static CLIENT_NETWORK_CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn init_client_gateway(store: crate::store::Store, manager: &Arc<crate::net_gateway::NetGatewayManager>) {
    let _ = CLIENT_GATEWAY.set(ClientGateway { store, manager: Arc::downgrade(manager) });
}

pub async fn builtin_proxy_url(s: &ClientNetworkSettings) -> Result<reqwest::Url> {
    let _settings = CLIENT_NETWORK_CHANGE.lock().await;
    let id = s.builtin_node_id.as_deref().context("请选择软件使用的内置代理节点")?;
    let saved = current();
    if saved.network_mode != "builtin" || saved.builtin_node_id.as_deref() != Some(id) {
        bail!("请先保存内置代理设置");
    }
    let gateway = CLIENT_GATEWAY.get().context("内置代理网关未启动")?;
    let node = gateway.store.subscription_node(id).await?
        .filter(|node| !node.is_orphaned)
        .context("内置代理节点已失效或被删除，请在网络设置中重新选择")?;
    let outbound = serde_json::from_str(&node.outbound_json).context("内置代理节点配置无效")?;
    gateway.manager.upgrade().context("内置代理网关未启动")?.client_proxy_url(outbound).await
}

pub async fn build_http_client_with(
    s: &ClientNetworkSettings,
    timeout: Duration,
) -> Result<reqwest::Client> {
    build_http_client_bound_to(s, timeout, None).await
}

async fn build_http_client_bound_to(
    s: &ClientNetworkSettings,
    timeout: Duration,
    local_address: Option<IpAddr>,
) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        // Never borrow ambient OS proxy variables behind our back; we apply our
        // own configured/detected proxy explicitly with bypass list support.
        .no_proxy()
        .local_address(local_address)
        .timeout(timeout)
        .user_agent(concat!("fury-agent/", env!("CARGO_PKG_VERSION")));

    if s.compat_mode {
        builder = builder.http1_only();
    }

    if s.network_mode == "builtin" {
        let proxy = reqwest::Proxy::all(builtin_proxy_url(s).await?)?;
        return builder.proxy(proxy).build().context("build sing-box client HTTP client");
    }

    if let Some(proxy_url) = effective_proxy_url(s) {
        let parsed = reqwest::Url::parse(&proxy_url)
            .with_context(|| format!("invalid client proxy URL: {proxy_url}"))?;
        let mut patterns = s.bypass_domains.clone();
        if s.network_mode == "system" {
            patterns.extend(detect_system_proxy().bypass_list);
        }
        let proxy = reqwest::Proxy::custom(move |target| {
            let host = target.host_str().unwrap_or_default();
            if domain_matches_bypass(host, &patterns) {
                None
            } else {
                Some(parsed.clone())
            }
        });
        builder = builder.proxy(proxy);
    }

    builder.build().context("build client HTTP client")
}

pub async fn build_http_client(timeout: Duration) -> Result<reqwest::Client> {
    build_http_client_with(&current(), timeout).await
}

/// Returns a normalized copy of `base` forced into `"direct"` mode while
/// retaining the configured IP query channel and compatibility flags.
pub fn direct_only_settings(base: &ClientNetworkSettings) -> ClientNetworkSettings {
    let mut direct = base.clone();
    normalize_in_place(&mut direct);
    direct.network_mode = "direct".to_string();
    direct
}

async fn probe_ip_via_settings(
    settings: &ClientNetworkSettings,
    local_address: Option<IpAddr>,
) -> LocalNetworkCheckResult {
    let mut normalized = settings.clone();
    normalize_in_place(&mut normalized);
    let settings = normalized;

    let proxy_used = effective_proxy_url(&settings).map(|u| masked_proxy_display(&u));
    // Local checks can try three providers per family under the desktop's 45-second deadline.
    let timeout = Duration::from_secs(if local_address.is_some() { 6 } else { 10 });
    let client = match build_http_client_bound_to(&settings, timeout, local_address).await {
        Ok(c) => c,
        Err(e) => {
            return LocalNetworkCheckResult {
                ok: false,
                mode: settings.network_mode,
                proxy_used,
                channel: settings.ip_check_channel,
                ip: None,
                country: None,
                country_code: None,
                city: None,
                timezone: None,
                org: None,
                latency_ms: None,
                error: Some(format!("{e:#}")),
            };
        }
    };

    let endpoints = resolve_ip_check_endpoints(&settings);
    let mut last_error: Option<String> = None;

    for endpoint in endpoints {
        let start = Instant::now();
        let res = client
            .get(&endpoint)
            .header("Accept", "application/json")
            .send()
            .await;
        match res {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    last_error = Some(format!("{endpoint} returned HTTP {}", status.as_u16()));
                    continue;
                }
                if let Ok(body) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(ip) = body
                        .get("ip")
                        .or_else(|| body.get("query"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        let country_code = body
                            .get("country_code")
                            .or_else(|| body.get("countryCode"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .or_else(|| {
                                body.get("country")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| s.len() == 2)
                                    .map(|s| s.to_ascii_uppercase())
                            });
                        let country = body
                            .get("country_name")
                            .or_else(|| body.get("country"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let city = body
                            .get("city")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);
                        let timezone = match body.get("timezone") {
                            Some(serde_json::Value::String(z)) if !z.trim().is_empty() => {
                                Some(z.trim().to_string())
                            }
                            Some(serde_json::Value::Object(obj)) => obj
                                .get("id")
                                .or_else(|| obj.get("name"))
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| s.trim().to_string()),
                            _ => None,
                        };
                        let org = body
                            .get("org")
                            .or_else(|| body.get("isp"))
                            .or_else(|| body.pointer("/connection/isp"))
                            .or_else(|| body.pointer("/connection/org"))
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);

                        return LocalNetworkCheckResult {
                            ok: true,
                            mode: settings.network_mode,
                            proxy_used,
                            channel: endpoint,
                            ip: Some(ip.to_string()),
                            country,
                            country_code,
                            city,
                            timezone,
                            org,
                            latency_ms: Some(start.elapsed().as_millis() as u64),
                            error: None,
                        };
                    }
                    last_error = Some(format!("{endpoint} 响应中未包含 IP 字段"));
                } else {
                    last_error = Some(format!("{endpoint} 返回了非 JSON 内容"));
                }
            }
            Err(e) => {
                last_error = Some(format!("{endpoint}: {e}"));
            }
        }
    }

    LocalNetworkCheckResult {
        ok: false,
        mode: settings.network_mode,
        proxy_used,
        channel: settings.ip_check_channel,
        ip: None,
        country: None,
        country_code: None,
        city: None,
        timezone: None,
        org: None,
        latency_ms: None,
        error: Some(last_error.unwrap_or_else(|| "网络检测失败".to_string())),
    }
}

/// Checks the direct local network, with IPv4 attempted before IPv6.
pub async fn check_local_network(
    override_settings: Option<ClientNetworkSettings>,
) -> LocalNetworkCheckResult {
    let base = override_settings.unwrap_or_else(current);
    let direct_cfg = direct_only_settings(&base);
    let ipv4 = probe_ip_via_settings(&direct_cfg, Some(Ipv4Addr::UNSPECIFIED.into())).await;
    if ipv4.ok {
        return ipv4;
    }

    let mut ipv6 = probe_ip_via_settings(&direct_cfg, Some(Ipv6Addr::UNSPECIFIED.into())).await;
    if !ipv6.ok {
        let ipv4_error = ipv4.error.as_deref().unwrap_or("网络检测失败");
        let ipv6_error = ipv6.error.as_deref().unwrap_or("网络检测失败");
        ipv6.error = Some(format!("IPv4 检测失败（{ipv4_error}），IPv6 检测失败（{ipv6_error}）"));
    }
    ipv6
}

/// Checks client proxy connectivity and exit IP via system proxy or custom proxy.
pub async fn check_proxy_network(
    override_settings: Option<ClientNetworkSettings>,
) -> ProxyNetworkCheckResult {
    let mut settings = override_settings.unwrap_or_else(current);
    normalize_in_place(&mut settings);

    match settings.network_mode.as_str() {
        "builtin" => {
            let probe = probe_ip_via_settings(&settings, None).await;
            ProxyNetworkCheckResult {
                ok: probe.ok,
                mode: probe.mode,
                proxy_used: None,
                source: Some("builtin".to_string()),
                reachable: Some(probe.ok),
                tcp_latency_ms: None,
                channel: probe.channel,
                ip: probe.ip,
                country: probe.country,
                country_code: probe.country_code,
                city: probe.city,
                timezone: probe.timezone,
                org: probe.org,
                latency_ms: probe.latency_ms,
                error: probe.error,
                system_proxy: None,
            }
        }
        "direct" => {
            let sys = detect_system_proxy();
            ProxyNetworkCheckResult {
                ok: false,
                mode: "direct".to_string(),
                proxy_used: None,
                source: None,
                reachable: None,
                tcp_latency_ms: None,
                channel: settings.ip_check_channel,
                ip: None,
                country: None,
                country_code: None,
                city: None,
                timezone: None,
                org: None,
                latency_ms: None,
                error: Some(
                    "当前网络模式为「直接连接」，代理网络检测仅适用于「系统代理」或「自定义代理」；检测直连出口请点击「检测本地网络」"
                        .to_string(),
                ),
                system_proxy: Some(sys),
            }
        }
        "custom" => {
            let host = settings.custom_proxy_host.trim().to_string();
            let port = settings.custom_proxy_port;
            if host.is_empty() || port == 0 {
                return ProxyNetworkCheckResult {
                    ok: false,
                    mode: "custom".to_string(),
                    proxy_used: None,
                    source: Some("custom".to_string()),
                    reachable: Some(false),
                    tcp_latency_ms: None,
                    channel: settings.ip_check_channel,
                    ip: None,
                    country: None,
                    country_code: None,
                    city: None,
                    timezone: None,
                    org: None,
                    latency_ms: None,
                    error: Some("请先填写有效的自定义代理服务器地址和端口 (1-65535)".to_string()),
                    system_proxy: None,
                };
            }

            let proxy_used = effective_proxy_url(&settings).map(|u| masked_proxy_display(&u));
            let tcp_start = Instant::now();
            let tcp_res = tokio::time::timeout(
                Duration::from_secs(4),
                tokio::net::TcpStream::connect((host.as_str(), port)),
            )
            .await;

            let tcp_latency_ms = match tcp_res {
                Ok(Ok(_stream)) => Some(tcp_start.elapsed().as_millis() as u64),
                Ok(Err(e)) => {
                    return ProxyNetworkCheckResult {
                        ok: false,
                        mode: "custom".to_string(),
                        proxy_used,
                        source: Some("custom".to_string()),
                        reachable: Some(false),
                        tcp_latency_ms: None,
                        channel: settings.ip_check_channel,
                        ip: None,
                        country: None,
                        country_code: None,
                        city: None,
                        timezone: None,
                        org: None,
                        latency_ms: None,
                        error: Some(format!("自定义代理 {host}:{port} 无法连接: {e}")),
                        system_proxy: None,
                    };
                }
                Err(_) => {
                    return ProxyNetworkCheckResult {
                        ok: false,
                        mode: "custom".to_string(),
                        proxy_used,
                        source: Some("custom".to_string()),
                        reachable: Some(false),
                        tcp_latency_ms: None,
                        channel: settings.ip_check_channel,
                        ip: None,
                        country: None,
                        country_code: None,
                        city: None,
                        timezone: None,
                        org: None,
                        latency_ms: None,
                        error: Some(format!("连接自定义代理 {host}:{port} 超时")),
                        system_proxy: None,
                    };
                }
            };

            let probe = probe_ip_via_settings(&settings, None).await;
            ProxyNetworkCheckResult {
                ok: probe.ok,
                mode: "custom".to_string(),
                proxy_used: probe.proxy_used.or(proxy_used),
                source: Some("custom".to_string()),
                reachable: Some(true),
                tcp_latency_ms,
                channel: probe.channel,
                ip: probe.ip,
                country: probe.country,
                country_code: probe.country_code,
                city: probe.city,
                timezone: probe.timezone,
                org: probe.org,
                latency_ms: probe.latency_ms,
                error: probe.error,
                system_proxy: None,
            }
        }
        _ => {
            let sys = check_system_proxy().await;
            let sys_proxy_display = sys.proxy_url.as_deref().map(masked_proxy_display);
            if !sys.enabled || sys.proxy_url.is_none() {
                return ProxyNetworkCheckResult {
                    ok: false,
                    mode: "system".to_string(),
                    proxy_used: None,
                    source: Some(sys.source.clone()),
                    reachable: Some(false),
                    tcp_latency_ms: None,
                    channel: settings.ip_check_channel,
                    ip: None,
                    country: None,
                    country_code: None,
                    city: None,
                    timezone: None,
                    org: None,
                    latency_ms: None,
                    error: Some(
                        "未检测到已开启的系统代理，请确认代理客户端已开启系统代理或切换为自定义代理"
                            .to_string(),
                    ),
                    system_proxy: Some(sys),
                };
            }
            if sys.reachable == Some(false) {
                let err = sys
                    .error
                    .clone()
                    .unwrap_or_else(|| "系统代理端口无法连接".to_string());
                let tcp_ms = sys.latency_ms;
                let source = sys.source.clone();
                return ProxyNetworkCheckResult {
                    ok: false,
                    mode: "system".to_string(),
                    proxy_used: sys_proxy_display,
                    source: Some(source),
                    reachable: Some(false),
                    tcp_latency_ms: tcp_ms,
                    channel: settings.ip_check_channel,
                    ip: None,
                    country: None,
                    country_code: None,
                    city: None,
                    timezone: None,
                    org: None,
                    latency_ms: None,
                    error: Some(err),
                    system_proxy: Some(sys),
                };
            }

            let probe = probe_ip_via_settings(&settings, None).await;
            let tcp_ms = sys.latency_ms;
            let source = sys.source.clone();
            ProxyNetworkCheckResult {
                ok: probe.ok,
                mode: "system".to_string(),
                proxy_used: probe.proxy_used.or(sys_proxy_display),
                source: Some(source),
                reachable: Some(true),
                tcp_latency_ms: tcp_ms,
                channel: probe.channel,
                ip: probe.ip,
                country: probe.country,
                country_code: probe.country_code,
                city: probe.city,
                timezone: probe.timezone,
                org: probe.org,
                latency_ms: probe.latency_ms,
                error: probe.error,
                system_proxy: Some(sys),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_windows_proxy_server_handles_bare_and_multi_protocol() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892")
                .as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:1080").as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );
        assert_eq!(
            parse_windows_proxy_server("socks5://127.0.0.1:1080").as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );
        assert_eq!(parse_windows_proxy_server("   "), None);
    }

    #[test]
    fn bypass_domain_matching_handles_wildcards_and_local() {
        let patterns = vec![
            "*.internal.lan".to_string(),
            ".cn".to_string(),
            "192.168.*".to_string(),
            "<local>".to_string(),
        ];
        assert!(domain_matches_bypass("localhost", &patterns));
        assert!(domain_matches_bypass("127.0.0.1", &patterns));
        assert!(domain_matches_bypass("api.internal.lan", &patterns));
        assert!(domain_matches_bypass("baidu.cn", &patterns));
        assert!(domain_matches_bypass("192.168.1.50", &patterns));
        assert!(domain_matches_bypass("my-nas", &patterns));
        assert!(!domain_matches_bypass("github.com", &patterns));
    }

    #[test]
    fn client_network_settings_roundtrip_and_endpoints() {
        let dir = std::env::temp_dir().join(format!("fury-cnet-test-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var_os("FURY_HOME");
        std::env::set_var("FURY_HOME", &dir);

        let def = current();
        assert_eq!(def.network_mode, "system");
        assert!(def.gateway_auto_start);

        let updated = save(&ClientNetworkSettings {
            network_mode: "custom".into(),
            builtin_node_id: None,
            compat_mode: true,
            custom_proxy_kind: "socks5".into(),
            custom_proxy_host: "127.0.0.1".into(),
            custom_proxy_port: 10808,
            custom_proxy_username: "user1".into(),
            custom_proxy_password: "secret".into(),
            auto_check_proxy_ip: false,
            ip_check_channel: "ipinfo".into(),
            ip_check_custom_url: String::new(),
            bypass_domains: vec!["localhost".into(), " *.corp.local ".into()],
            gateway_auto_start: false,
            strict_system_isolation: true,
        })
        .unwrap();

        assert_eq!(updated.network_mode, "custom");
        assert!(!updated.gateway_auto_start);
        assert!(updated.strict_system_isolation);
        assert_eq!(
            effective_proxy_url(&updated).as_deref(),
            Some("socks5h://user1:secret@127.0.0.1:10808")
        );
        assert_eq!(
            resolve_ip_check_endpoints(&updated),
            vec!["https://ipinfo.io/json".to_string()]
        );
        let reloaded = load();
        assert_eq!(reloaded, updated);

        match prev {
            Some(v) => std::env::set_var("FURY_HOME", v),
            None => std::env::remove_var("FURY_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn direct_only_settings_forces_direct_mode_and_preserves_channel() {
        let custom = ClientNetworkSettings {
            network_mode: "custom".into(),
            compat_mode: true,
            custom_proxy_kind: "socks5".into(),
            custom_proxy_host: "127.0.0.1".into(),
            custom_proxy_port: 10808,
            ip_check_channel: "ipinfo".into(),
            ..Default::default()
        };
        let direct = direct_only_settings(&custom);
        assert_eq!(direct.network_mode, "direct");
        assert_eq!(effective_proxy_url(&direct), None);
        assert_eq!(direct.ip_check_channel, "ipinfo");
        assert!(direct.compat_mode);
    }

    #[tokio::test]
    async fn local_network_check_prefers_ipv4_and_can_fall_back_to_ipv6() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        for (address, expected_ip) in [
            (IpAddr::V4(Ipv4Addr::LOCALHOST), "192.0.2.7"),
            (IpAddr::V6(Ipv6Addr::LOCALHOST), "2001:db8::7"),
        ] {
            let listener = match tokio::net::TcpListener::bind((address, 0)).await {
                Ok(listener) => listener,
                Err(error) if address.is_ipv6() && (
                    matches!(error.kind(), std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported)
                    || error.raw_os_error() == Some(10047)
                ) => {
                    eprintln!("IPv6 loopback unavailable: {error}");
                    continue;
                }
                Err(error) => panic!("could not bind mock probe: {error}"),
            };
            let endpoint = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                assert_ne!(socket.read(&mut request).await.unwrap(), 0);
                let body = format!(r#"{{"ip":"{expected_ip}"}}"#);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len(),
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            let settings = ClientNetworkSettings {
                network_mode: "direct".into(),
                ip_check_channel: "custom".into(),
                ip_check_custom_url: endpoint,
                ..Default::default()
            };

            if address.is_ipv6() {
                let ipv4 = probe_ip_via_settings(&settings, Some(Ipv4Addr::UNSPECIFIED.into())).await;
                assert!(!ipv4.ok, "an IPv4-only probe reached the IPv6 endpoint");
            }
            let result = check_local_network(Some(settings)).await;
            assert!(result.ok, "local probe failed: {:?}", result.error);
            assert_eq!(result.ip.as_deref(), Some(expected_ip));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn builtin_mode_preserves_selection_and_requires_a_binding() {
        let mut settings = ClientNetworkSettings {
            network_mode: " Builtin ".into(),
            builtin_node_id: Some(" mock-node ".into()),
            ..Default::default()
        };
        normalize_in_place(&mut settings);
        assert_eq!(settings.network_mode, "builtin");
        assert_eq!(settings.builtin_node_id.as_deref(), Some("mock-node"));
        assert!(effective_proxy_url(&settings).is_none());
        settings.builtin_node_id = None;
        assert!(build_http_client_with(&settings, Duration::from_secs(1)).await.is_err());
    }

    #[tokio::test]
    async fn check_proxy_network_rejects_direct_and_incomplete_custom() {
        let direct = ClientNetworkSettings {
            network_mode: "direct".into(),
            ..Default::default()
        };
        let r_direct = check_proxy_network(Some(direct)).await;
        assert!(!r_direct.ok);
        assert_eq!(r_direct.mode, "direct");
        assert!(r_direct.error.is_some());

        let bad_custom = ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "http".into(),
            custom_proxy_host: String::new(),
            custom_proxy_port: 0,
            ..Default::default()
        };
        let r_custom = check_proxy_network(Some(bad_custom)).await;
        assert!(!r_custom.ok);
        assert_eq!(r_custom.mode, "custom");
        assert_eq!(r_custom.reachable, Some(false));
        assert!(r_custom.error.is_some());
    }

    #[tokio::test]
    async fn resolve_window_upstream_follows_client_network_modes_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("fury-cnet-win-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = crate::store::Store::open(&dir.join("agent.db")).await.unwrap();
        let gw = crate::net_gateway::NetGatewayManager::new();

        let no_sys = SystemProxyInfo {
            enabled: false,
            source: "test".into(),
            proxy_url: None,
            raw_server: None,
            bypass_list: Vec::new(),
            reachable: None,
            latency_ms: None,
            error: None,
        };

        // 1. direct -> Upstream::Direct
        let direct_cfg = ClientNetworkSettings {
            network_mode: "direct".into(),
            ..Default::default()
        };
        let r_direct = resolve_window_upstream_with(&direct_cfg, &store, &gw, no_sys.clone())
            .await
            .unwrap();
        assert_eq!(r_direct.mode, "direct");
        assert_eq!(r_direct.fingerprint, "client_net:direct");
        assert!(matches!(r_direct.upstream, crate::relay::Upstream::Direct));

        // 2. system (disabled) -> Upstream::Direct
        let sys_cfg = ClientNetworkSettings {
            network_mode: "system".into(),
            ..Default::default()
        };
        let r_sys_off = resolve_window_upstream_with(&sys_cfg, &store, &gw, no_sys.clone())
            .await
            .unwrap();
        assert_eq!(r_sys_off.mode, "system");
        assert_eq!(r_sys_off.fingerprint, "client_net:system:direct");
        assert!(matches!(r_sys_off.upstream, crate::relay::Upstream::Direct));

        // 3. system (enabled HTTP & SOCKS5) -> corresponding Upstream
        let sys_http = SystemProxyInfo {
            enabled: true,
            source: "test".into(),
            proxy_url: Some("http://127.0.0.1:7890".into()),
            raw_server: Some("127.0.0.1:7890".into()),
            bypass_list: Vec::new(),
            reachable: None,
            latency_ms: None,
            error: None,
        };
        let r_sys_http = resolve_window_upstream_with(&sys_cfg, &store, &gw, sys_http)
            .await
            .unwrap();
        assert!(matches!(
            r_sys_http.upstream,
            crate::relay::Upstream::Http { ref host, port: 7890, tls: false, .. } if host == "127.0.0.1"
        ));

        let sys_socks = SystemProxyInfo {
            enabled: true,
            source: "test".into(),
            proxy_url: Some("socks5h://127.0.0.1:7891".into()),
            raw_server: Some("socks=127.0.0.1:7891".into()),
            bypass_list: Vec::new(),
            reachable: None,
            latency_ms: None,
            error: None,
        };
        let r_sys_socks = resolve_window_upstream_with(&sys_cfg, &store, &gw, sys_socks)
            .await
            .unwrap();
        assert!(matches!(
            r_sys_socks.upstream,
            crate::relay::Upstream::Socks5 { ref host, port: 7891, .. } if host == "127.0.0.1"
        ));

        // 4. custom -> preserves special characters in auth; incomplete fails closed
        let custom_socks = ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "socks5".into(),
            custom_proxy_host: "127.0.0.1".into(),
            custom_proxy_port: 10808,
            custom_proxy_username: "user@one".into(),
            custom_proxy_password: "p:w%d/1".into(),
            ..Default::default()
        };
        let r_custom_socks = resolve_window_upstream_with(&custom_socks, &store, &gw, no_sys.clone())
            .await
            .unwrap();
        assert_eq!(r_custom_socks.fingerprint, "client_net:custom:socks5://127.0.0.1:10808");
        match r_custom_socks.upstream {
            crate::relay::Upstream::Socks5 { host, port, auth } => {
                assert_eq!(host, "127.0.0.1");
                assert_eq!(port, 10808);
                let creds = auth.unwrap();
                assert_eq!(creds.username, "user@one");
                assert_eq!(creds.password, "p:w%d/1");
            }
            _ => panic!("expected socks5 upstream"),
        }

        let custom_https = ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "https".into(),
            custom_proxy_host: "proxy.example.invalid".into(),
            custom_proxy_port: 8443,
            ..Default::default()
        };
        let r_custom_https = resolve_window_upstream_with(&custom_https, &store, &gw, no_sys.clone())
            .await
            .unwrap();
        assert!(matches!(
            r_custom_https.upstream,
            crate::relay::Upstream::Http { ref host, port: 8443, tls: true, auth: None } if host == "proxy.example.invalid"
        ));

        let bad_custom = ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "http".into(),
            custom_proxy_host: String::new(),
            custom_proxy_port: 0,
            ..Default::default()
        };
        assert!(resolve_window_upstream_with(&bad_custom, &store, &gw, no_sys.clone()).await.is_err());

        // 5. builtin -> missing node ID or missing node fails closed
        let builtin_none = ClientNetworkSettings {
            network_mode: "builtin".into(),
            builtin_node_id: None,
            ..Default::default()
        };
        assert!(resolve_window_upstream_with(&builtin_none, &store, &gw, no_sys.clone()).await.is_err());

        let builtin_missing = ClientNetworkSettings {
            network_mode: "builtin".into(),
            builtin_node_id: Some("missing-node-id".into()),
            ..Default::default()
        };
        assert!(resolve_window_upstream_with(&builtin_missing, &store, &gw, no_sys).await.is_err());

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
