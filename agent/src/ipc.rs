// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! The channel the desktop shell talks to.
//!
//! Not a TCP port, deliberately (docs/01): nothing is listening on the network,
//! and the operating system's own access control is what stands in the way. On
//! a machine where a browser is running arbitrary sites' JavaScript all day, a
//! `127.0.0.1` port is reachable from a page; a Unix socket on macOS and a
//! named pipe with an explicit DACL on Windows are not.
//!
//! Which of the two, and everything that differs between them, is
//! `fury_platform::ipc` — the transport is deliberately not visible from here,
//! so that this file is about the protocol and nothing else.
//!
//! The protocol is newline-delimited JSON, one request per line, one response
//! per line. No framing beyond that, no streaming, no subscriptions — the shell
//! polls, and a protocol it can be debugged with by `nc` is worth more here than
//! one that saves a few bytes.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::launcher;
use crate::paths;
use crate::store::{Profile, Proxy, Store};

#[derive(Debug, Deserialize)]
struct Request {
    #[serde(default)]
    id: u64,
    method: String,
    #[serde(default)]
    params: serde_json::Value,
}

#[derive(Debug, Serialize)]
struct Response {
    id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    err: Option<String>,
    /// A stable name for this failure, when it is one the interface should say
    /// in the operator's own language.
    ///
    /// The agent is written in Rust and has no idea which language the window
    /// is in, so an English sentence from here used to land verbatim in a
    /// Russian interface — see the refusal to launch a profile with no proxy,
    /// which is the one an operator meets first. `err` stays as the fallback:
    /// an untranslated sentence beats a bare code.
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
}

/// What a team launch is handed in place of this machine's vault.
struct TeamKeys {
    /// Wraps the bundle's data key. Derived by the shell from the organisation
    /// key; never the organisation key itself.
    profile_key: [u8; 32],
    /// What the browser encrypts cookies with. Carried, not derived, once the
    /// organisation key has been rotated -- see migration 0020.
    cookie_key: Option<[u8; 32]>,
    key_generation: Option<i32>,
}

/// A 32-byte key passed as 64 hex characters, or absent.
fn key_param(params: &serde_json::Value, name: &str) -> anyhow::Result<Option<[u8; 32]>> {
    let Some(v) = params.get(name).and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    let bytes: Option<Vec<u8>> = (v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        (0..64)
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&v[i..i + 2], 16).ok())
            .collect()
    });
    bytes
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("{name} must be 64 hex characters"))
}

/// A failure with a name the interface can translate.
///
/// Carried through `anyhow` like any other error and recovered by downcast at
/// the edge, so nothing between here and the bail site has to learn about it.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Coded {
    pub code: &'static str,
    pub message: String,
}

/// One profile a bulk action could not take, for the interface to name.
///
/// The code goes with the sentence. Warming and mirroring launch whatever is
/// not open yet, and a launch refused there was shown as the agent's English
/// text, beside the translated banner the Open button raises for the very same
/// refusal: two notices, one of them in the wrong language.
fn refusal(id: &str, e: &anyhow::Error) -> serde_json::Value {
    serde_json::json!({ "id": id, "reason": e.to_string(), "code": e.downcast_ref::<Coded>().map(|c| c.code) })
}

/// Why a proxy check failed, as (code, sentence).
///
/// A refused login, a SOCKS server that takes no login at all and a port
/// nothing listens on all used to read "Could not connect to the proxy." A
/// tester with a working-looking socks5 line got that and nothing to act on
/// (12.10.2026). The check goes through the relay now (`relay::via`), whose
/// error names the cause; this reads the relay's error when there is one and
/// reqwest's when the proxy was fine and the request after it was not.
async fn check_failure(upstream: &crate::relay::Upstream, endpoint: &str, e: Option<&reqwest::Error>) -> (&'static str, String) {
    use crate::relay::RelayError;
    // A WireGuard peer does not refuse anything: a wrong key, a revoked config
    // or a blocked port all look like silence, because the peer drops a
    // handshake it cannot authenticate without a word. And "try the other
    // type (socks5 / http)" means nothing for a tunnel.
    if let crate::relay::Upstream::WireGuard(tunnel, _) = upstream {
        // Asked of the tunnel rather than read off the error: the resolver
        // inside the tunnel gives up before the check's own timeout, so a
        // silent peer used to come back as "the tunnel is up, check DNS" —
        // measured on the 0.3.18 release agent against a port that never
        // answers (14.10.2026).
        if !tunnel.answered() {
            return ("wgSilent", "The WireGuard server did not answer.".into());
        }
        return match crate::relay::explain(upstream.clone(), endpoint).await {
            Some(RelayError::ConnectRejected { reason, .. }) => {
                ("wgTunnel", format!("The tunnel is up but could not reach the checker ({reason})."))
            }
            Some(other) => ("wgTunnel", format!("The tunnel failed ({other}).")),
            None => match e {
                Some(e) => reqwest_failure(e),
                None => ("other", "The check failed: the IP checker answered 502 Bad Gateway.".into()),
            },
        };
    }
    if e.is_some_and(|e| e.is_timeout()) {
        return ("timeout", "The proxy did not answer in time.".into());
    }
    match crate::relay::explain(upstream.clone(), endpoint).await {
        Some(RelayError::AuthRejected) => {
            return ("socksAuth", "The proxy refused the login and password.".into())
        }
        Some(RelayError::NoLoginAccepted) => {
            return ("socksNoLogin", "The proxy does not accept a login and password; it may allow this computer's IP address instead.".into())
        }
        Some(RelayError::UpstreamUnreachable(io)) => {
            return ("unreachable", format!("Nothing answers at this address and port ({io})."))
        }
        Some(RelayError::ConnectRejected { reason, .. }) => {
            return ("tunnel", format!("The proxy answered but refused to connect onward ({reason})."))
        }
        // An https:// address that is not a TLS proxy, or whose certificate
        // this machine does not trust (issue 37). The first comes with the
        // http button from `speaks_instead` when plain HTTP works.
        Some(RelayError::WrongProtocol { expected: "HTTPS", saw }) => {
            return ("notTls", format!("This address does not speak TLS: {saw}."))
        }
        Some(RelayError::ProxyCertificate(why)) => {
            return ("tlsCert", format!("The proxy speaks TLS, but this computer does not trust its certificate ({why}), so the login was not sent."))
        }
        Some(other) => return ("connect", format!("Could not connect to the proxy ({other}).")),
        None => {}
    }
    match e {
        Some(e) => reqwest_failure(e),
        None => ("other", "The check failed: the IP checker answered 502 Bad Gateway.".into()),
    }
}

fn reqwest_failure(e: &reqwest::Error) -> (&'static str, String) {
    let mut cause = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        cause = s.to_string();
        src = s.source();
    }
    if e.is_connect() {
        ("connect", format!("Could not connect to the proxy ({cause})."))
    } else {
        ("other", format!("The check failed: {cause}"))
    }
}

/// A profile that is open right now.
struct Running {
    child: fury_platform::ManagedChild,
    profile_id: String,
    /// Set when this launch came from a team server: what to push back to, and
    /// the version that was pulled, so the upload can refuse to clobber someone
    /// who saved in between.
    server: Option<(crate::sync::Server, i32)>,
    /// For a team profile: the key its bundle is wrapped under, derived by the
    /// shell from the organisation key. Absent for a profile that lives only
    /// here, which uses this machine's vault instead.
    profile_key: Option<[u8; 32]>,
    /// The organisation key generation `profile_key` comes from, as the shell
    /// checked it. Sent with the bundle so a server whose key has been
    /// replaced since refuses it instead of storing what nobody can open.
    key_generation: Option<i32>,
    /// Proof that this machine is the one running the browser. The server
    /// requires it on upload, so it has to outlive the heartbeat that also
    /// uses it — the push happens after the browser is already gone.
    lock_token: Option<String>,
    /// Renews the lock while the browser runs. Aborted on stop — a lock kept
    /// alive after the browser closed is a profile nobody else can open.
    heartbeat: Option<tokio::task::JoinHandle<()>>,
    #[allow(dead_code)] // reported by `status`; kept for the automation API
    relay_port: u16,
    /// Present when this launch was allowed CDP. Kept so a cookie read on an
    /// already-open profile reuses the browser that is there rather than
    /// starting a second one on the same directory — two Chromiums on one
    /// user-data-dir is how a cookie jar gets corrupted.
    ws_endpoint: Option<String>,
    /// Started in the background (MCP's `background: true`). The page tools
    /// then tell the page it has focus while they act on it; see browse.rs.
    background: bool,
    via_gateway: bool,
    restrictions: fury_shared::rbac::LaunchRestrictions,
    /// Must be shut down explicitly when the profile closes.
    relay: crate::relay::RelayHandle,
    wfp: Arc<fury_platform::WfpPolicyManager>,
    #[allow(dead_code)]
    wfp_enforced: bool,
    runtime_tmp: Option<paths::RuntimeTmpDir>,
}

/// The backstop for an entry that leaves the map by any road but `stop`.
///
/// `stop` is the only teardown -- push, unlock, relay, heartbeat, WFP -- and it
/// aborts/shuts down all tasks itself.
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(beat) = self.heartbeat.take() {
            beat.abort();
        }
        self.relay.shutdown();
        self.wfp.unregister_profile(&self.profile_id);
    }
}

pub struct Agent {
    store: Store,
    running: Mutex<HashMap<String, Running>>,
    /// Profiles whose launch has begun and whose browser is not in `running`
    /// yet. Checked and taken under the `running` lock, with it, so that two
    /// launches of one profile cannot both get past "already open" in the
    /// seconds a launch takes (exit check, bundle pull). See [`Opening`].
    opening: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Deliberately NOT a field holding the path. See [`Self::core`].
    /// Progress of a core download, if one was asked for. Shared rather than
    /// owned because the download outlives the IPC call that started it: 134 MB
    /// is minutes, and a call that blocks for minutes is a shell that looks
    /// hung. See core_download.rs.
    core_download: crate::core_download::Shared,
    /// The synchronised-windows group, empty when none is running. See mirror.rs.
    mirror: Arc<crate::mirror::Hub>,
    /// Profiles being warmed — visiting a list of sites. See warm.rs.
    warmer: Arc<crate::warm::Warmer>,
    /// Farming plans: warm-ups on a schedule, over days. See farm.rs.
    farms: Arc<Mutex<crate::farm::Farms>>,
    /// A handle back to the Arc this agent lives in, for background work
    /// that outlives the IPC call that started it — a warm-up closing its
    /// browser through `stop`, so a team profile still pushes its bundle.
    me: std::sync::OnceLock<std::sync::Weak<Agent>>,
    /// The shell quit while profiles were open: go once the last one has
    /// closed (and pushed its bundle). See `agent.shutdown`.
    exit_when_idle: std::sync::atomic::AtomicBool,
    net_gateway: Arc<crate::net_gateway::NetGatewayManager>,
    kernel_downloads: Arc<Mutex<HashMap<String, crate::kernels::KernelDownloadProgress>>>,
    wfp: Arc<fury_platform::WfpPolicyManager>,
}

struct UnbindGatewayOnDrop {
    gw: Option<Arc<crate::net_gateway::NetGatewayManager>>,
    profile_id: String,
}

impl Drop for UnbindGatewayOnDrop {
    fn drop(&mut self) {
        if let Some(gw) = self.gw.take() {
            let id = std::mem::take(&mut self.profile_id);
            tokio::spawn(async move { gw.unbind_profile_if_running(&id).await });
        }
    }
}

/// A profile's place in [`Agent::opening`], given back when dropped.
///
/// Dropped on every way out of a launch: success (the browser is in `running`
/// by then), an error at any of its `?`, and a launch future dropped half way
/// -- an IPC client that went away -- which an explicit release at each
/// return would miss.
struct Opening {
    set: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    id: String,
}

impl Opening {
    /// None when a launch of this profile is already under way.
    fn take(set: &Arc<std::sync::Mutex<std::collections::HashSet<String>>>, id: &str) -> Option<Self> {
        let fresh = set.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string());
        fresh.then(|| Self { set: Arc::clone(set), id: id.to_string() })
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.set.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

/// What the exit checker can tell us about where a proxy comes out.
///
/// Every field optional and independently so: a checker that answers with an
/// address and no timezone is a real thing, and a struct that made them travel
/// together would force a caller to choose between using nothing and using a
/// guess.
#[derive(Debug, Default, Clone)]
pub struct ExitFacts {
    pub ip: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    /// "lat,lng" as reported. Kept as the checker wrote it so that whatever
    /// stores it and whatever reads it cannot disagree about rounding.
    pub location: Option<String>,
}

/// Split "lat,lng" into a pair, or nothing.
///
/// Refuses anything outside the real ranges rather than clamping. A clamped
/// coordinate is a coordinate somebody typed wrong, and answering a page with
/// latitude 90 because the input said 900 is worse than answering with an
/// error — a browser sitting exactly on the north pole is a browser nobody has.
pub fn parse_location(raw: &str) -> Option<(f64, f64)> {
    let (lat, lng) = raw.trim().split_once(',')?;
    let lat: f64 = lat.trim().parse().ok()?;
    let lng: f64 = lng.trim().parse().ok()?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return None;
    }
    Some((lat, lng))
}

/// What to open on this launch.
///
/// The pages a profile is set to open on start open on EVERY launch. The
/// browser also restores its previous session (see launcher.rs) and pages
/// passed on top of a restored session are added to it, so a start page left
/// open at the last close comes back twice. That is the price, chosen
/// 10.11.2026: from 03.08 they opened on the first launch only, which made the
/// setting do nothing from the second launch on, editing the list included,
/// and was reported as "does not work". Telling which pages the session will
/// bring back means reading its file, and Chromium 157 is moving that file
/// under encryption (`Default/Sessions_Encrypted`).
///
/// With nothing configured, the start page opens on the first launch and
/// never again: it is proof that the disguise and the exit are working, wanted
/// once, and on the tenth launch it was a tab the operator closed by hand.
///
/// "Has it been opened before" is asked of the directory rather than of a flag
/// in the database, for the same reason `running` is: a flag can be wrong after
/// a crash, or after a bundle is unpacked from a colleague's machine, and the
/// Sessions directory is the very thing the browser will read a moment later.
fn start_urls_for(dir: &std::path::Path, configured: &[String], start_page: &str) -> Vec<String> {
    if !configured.is_empty() {
        return configured.to_vec();
    }
    let chrome_profile = dir.join("Default");
    if chrome_profile.join("Sessions").is_dir() || chrome_profile.join("Sessions_Encrypted").is_dir() {
        return Vec::new();
    }
    vec![start_page.to_string()]
}

impl Agent {
    pub async fn new() -> anyhow::Result<Arc<Self>> {
        paths::ensure_data_dir()?;
        paths::cleanup_orphan_runtime_tmp_dirs();
        let store = Store::open(&paths::db_path()).await?;
        // Every installation starts with somewhere to put a profile.
        store.default_project().await?;
        // Warm the keychain on its own thread. If the OS wants to ask about it,
        // it asks while the agent is already listening rather than instead of.
        store.vault_handle().prime();

        // Put the CDM where the browser looks, if this machine has one to give.
        //
        // Never fatal, and never blocking a launch: a machine with no Chrome
        // installed is a machine that gets a browser without DRM, which is a
        // detectable browser but a working one. Refusing to start over it would
        // trade a fingerprint problem for an outage.
        //
        // Done once at startup rather than per launch — it is a file copy of
        // about 19 MB, it is idempotent, and doing it while a user waits for a
        // profile to open would be felt.
        //
        // Not on macOS: there each profile gets it in its own directory at
        // launch (launcher::spawn), because writing into the signed core is
        // what made Gatekeeper call it damaged (widevine.rs).
        if let Some(core) = crate::core_binary().filter(|_| !cfg!(target_os = "macos")) {
            match crate::widevine::destination_for(&core) {
                Some(dest) => match crate::widevine::stage(&dest) {
                    Ok(s) => tracing::info!(
                        bytes = s.bytes,
                        from = %s.from.display(),
                        "staged the Widevine CDM from the Chrome on this machine"
                    ),
                    Err(e) => tracing::warn!(
                        error = %e,
                        "no Widevine CDM staged — DRM video will not play, and \
                         requestMediaKeySystemAccess will refuse where real Chrome accepts"
                    ),
                },
                None => tracing::warn!("could not work out where the CDM belongs for this core"),
            }
        }

        let agent = Arc::new(Self {
            store,
            running: Mutex::new(HashMap::new()),
            opening: Default::default(),
            core_download: Default::default(),
            mirror: crate::mirror::Hub::new(),
            warmer: crate::warm::Warmer::new(),
            farms: Arc::new(Mutex::new(crate::farm::Farms::load(paths::farms_file()))),
            exit_when_idle: std::sync::atomic::AtomicBool::new(false),
            me: std::sync::OnceLock::new(),
            net_gateway: Arc::new(crate::net_gateway::NetGatewayManager::new()),
            kernel_downloads: Arc::new(Mutex::new(HashMap::new())),
            wfp: Arc::new(fury_platform::WfpPolicyManager::new()),
        });
        let _ = agent.me.set(Arc::downgrade(&agent));
        Ok(agent)
    }

    /// Start a warm-up on a browser that is running with its debugging port.
    ///
    /// Closing afterwards goes through the same path the Close button takes,
    /// so a team profile still pushes its bundle — the cookies it just
    /// collected are the point. A farming session closes even after an error:
    /// nobody is there to close it, and an open profile is one the next
    /// session leaves alone. One the operator stopped stays open; they stopped
    /// it to look.
    async fn start_warm(&self, id: &str, name: &str, ws: &str, plan: crate::warm::Plan) -> anyhow::Result<()> {
        let agent = self.me.get().and_then(|w| w.upgrade());
        let farms = Arc::clone(&self.farms);
        let pid = id.to_string();
        let close = plan.close_after;
        let farm_id = plan.farm_id.clone();
        self.warmer
            .start(id, name, ws, plan, move |last| {
                Box::pin(async move {
                    if let Some(fid) = &farm_id {
                        farms.lock().await.report(fid, &pid, &last);
                    }
                    let close = close && !last.stopped && (last.error.is_none() || farm_id.is_some());
                    if let (true, Some(agent)) = (close, agent) {
                        let _ = agent.stop(&pid).await;
                    }
                })
            })
            .await
    }

    /// Profiles with a browser open on this machine right now.
    async fn open_ids(&self) -> std::collections::HashSet<String> {
        self.running.lock().await.keys().cloned().collect()
    }

    /// The farming loop: every half minute, close days that are over, plan
    /// the next ones, and start the local sessions that are due. Team sessions
    /// wait for the shell (`farm.due`). See farm.rs.
    pub fn start_farming(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                tick.tick().await;
                let Some(agent) = me.upgrade() else { return };
                let open = agent.open_ids().await;
                let starts = {
                    let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::from_entropy();
                    agent.farms.lock().await.step(chrono::Utc::now(), &open, &mut rng)
                };
                for s in starts {
                    let fid = s.plan.farm_id.clone().unwrap_or_default();
                    if let Err(e) = agent.farm_local(&s).await {
                        tracing::warn!(profile = %s.profile_id, error = %e, "a farming session did not start");
                        agent.farms.lock().await.fail(&fid, &s.profile_id, &e.to_string());
                    }
                }
            }
        });
    }

    pub fn init_client_gateway(&self) {
        crate::client_net::init_client_gateway(self.store.clone(), &self.net_gateway);
    }

    /// Starts the embedded `sing-box` gateway automatically on daemon boot when configured.
    pub fn maybe_autostart_gateway(self: &Arc<Self>) {
        if !crate::client_net::current().gateway_auto_start {
            return;
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let Some(agent) = me.upgrade() else { return };
            match agent.net_gateway.start_and_status().await {
                Ok(st) => tracing::info!(
                    port = ?st.port,
                    version = ?st.sing_box_version,
                    "embedded sing-box gateway auto-started"
                ),
                Err(e) => tracing::warn!(
                    error = %format!("{e:#}"),
                    "embedded sing-box gateway auto-start failed"
                ),
            }
        });
    }

    /// Open a local profile with its debugging port and warm it.
    async fn farm_local(&self, s: &crate::farm::Start) -> anyhow::Result<()> {
        self.launch(&s.profile_id, None, None, None, None, None, true, false, false).await?;
        let ws = self
            .running
            .lock()
            .await
            .get(&s.profile_id)
            .and_then(|r| r.ws_endpoint.clone())
            .ok_or_else(|| anyhow::anyhow!("no debugging port after launch"))?;
        let name = self
            .store
            .profiles(None)
            .await?
            .into_iter()
            .find(|p| p.id == s.profile_id)
            .map(|p| p.name)
            .unwrap_or_else(|| s.name.clone());
        if let Err(e) = self.start_warm(&s.profile_id, &name, &ws, s.plan.clone()).await {
            let _ = self.stop(&s.profile_id).await;
            return Err(e);
        }
        Ok(())
    }

    /// Where the browser is, looked up now rather than remembered.
    ///
    /// It used to be a field, filled once when the agent started, and that is
    /// exactly as wrong as it sounds the moment the agent installs a core
    /// itself. Reported 22.09.2026 and reproduced on the build box: the
    /// download finished, the install succeeded, `chrome.exe` was on disk --
    /// and the same agent went on answering `"core": null`, so the shell kept
    /// showing "the browser is not installed yet" over a browser that was, with
    /// no error anywhere, because nothing had failed.
    ///
    /// The bar was the visible half. The other two readers are worse: a profile
    /// would refuse to launch with "no core binary found", and `core.download`
    /// guards on this -- so the next press downloaded 146 MB again, installed it
    /// again, and changed nothing again. Only restarting the agent broke the
    /// loop, and the application never restarts it.
    ///
    /// Cheap enough to do per call: a few `exists()` on paths, and a legacy
    /// directory check that returns on its first condition once there is
    /// nothing to move.
    /// The core to launch: found, verified, and the Chrome this agent claims to be.
    fn core(&self) -> Option<std::path::PathBuf> {
        if let Ok(explicit) = std::env::var("FURY_CORE") {
            let p = std::path::PathBuf::from(explicit);
            if p.exists() {
                return Some(p);
            }
        }
        crate::kernels::resolve_for_launch(None)
            .ok()
            .map(|k| k.binary_path)
            .filter(|exe| crate::core_outdated(exe).is_none())
    }

    /// Nothing open and nothing in flight that this process has to finish:
    /// no browser alive, no core download half done.
    async fn idle(&self) -> bool {
        let none_open = {
            let mut running = self.running.lock().await;
            running.iter_mut().all(|(_, e)| matches!(e.child.try_wait(), Ok(Some(_))))
        };
        none_open && !self.core_download.lock().await.running
    }

    /// Notice browsers the operator closed from their own window.
    ///
    /// Until this existed the shell learned a profile had closed only when
    /// somebody pressed Close in the shell, or tried to launch it again — the
    /// list reported `running` straight from the supervisor map and nothing
    /// ever took a dead child out of it. So a profile closed by its own red
    /// button stayed "open" in the interface, could not be reopened, and its
    /// relay went on listening and forwarding to the customer's upstream.
    ///
    /// A poll rather than a wait per child: `stop` already does the whole
    /// teardown — SIGHUP, relay, heartbeat, lock, and the bundle push for a
    /// team profile — and reaching it from one place keeps a closed-by-hand
    /// profile and a closed-by-button profile on exactly the same path. Two
    /// seconds is far below what anyone notices and costs a `waitpid` per open
    /// profile.
    fn start_reaper(self: &Arc<Self>) {
        let agent = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let gone: Vec<String> = {
                    let mut running = agent.running.lock().await;
                    running
                        .iter_mut()
                        .filter_map(|(id, entry)| match entry.child.try_wait() {
                            Ok(Some(_)) => Some(id.clone()),
                            _ => None,
                        })
                        .collect()
                };
                for id in gone {
                    tracing::info!(profile = %id, "browser closed from its own window");
                    if let Err(e) = agent.stop(&id).await {
                        tracing::warn!(profile = %id, error = format!("{e:#}"), "could not tidy up after it");
                    }
                }
                // After the stops above, so a team profile's bundle has been
                // pushed before the process that pushes it goes.
                if agent.exit_when_idle.load(std::sync::atomic::Ordering::SeqCst) && agent.idle().await {
                    tracing::info!("the last profile closed after the shell quit; exiting");
                    std::process::exit(0);
                }
            }
        });
    }

    /// Listen until the process is stopped.
    pub async fn serve(self: Arc<Self>) -> anyhow::Result<()> {
        self.start_reaper();
        // What earlier runs and earlier versions left in dock.noindex: one copy
        // per profile ever opened, each one listed by Finder's Open With.
        // Safe beside another agent: tidy keeps any copy a process runs from.
        #[cfg(target_os = "macos")]
        tokio::task::spawn_blocking(crate::dock::tidy);
        let endpoint = paths::ipc_endpoint();

        // Ask before binding. A Unix socket file left by a crash makes bind()
        // fail with "address in use" forever, and removing one that is still
        // live would be worse — so if something answers, another agent owns
        // this machine and this one should say so rather than take the address.
        //
        // The same check earns its keep on Windows for a different reason: a
        // pipe name is machine-wide, and `Stream::connect` refuses a pipe this
        // user does not own, so a squatted name is reported here as a refusal
        // rather than surfacing later as a shell that cannot talk to anything.
        if fury_platform::Stream::connect(&endpoint).await.is_ok() {
            anyhow::bail!("another fury-agent is already running on this machine ({endpoint})");
        }

        // The address is the whole authorisation story: anyone who can open it
        // can launch profiles and read proxy credentials. `bind` is what makes
        // it private — 0600 on the socket, an owner-only DACL on the pipe.
        let mut listener = fury_platform::Listener::bind(&endpoint)?;

        tracing::info!(agent = %endpoint, "agent listening");

        loop {
            // Out of descriptors is waited out, not returned. Returning it
            // ended the process, and with it every open profile's relay: a
            // tester's agent restarted 39 times in a day this way, 18.10.2026.
            let stream = match listener.accept().await {
                Ok(s) => s,
                Err(e) if fury_platform::is_out_of_descriptors(&e) => {
                    tracing::warn!(error = %e, "agent socket: out of file descriptors, waiting");
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let agent = Arc::clone(&self);
            tokio::spawn(async move {
                if let Err(e) = agent.handle_connection(stream).await {
                    tracing::debug!(error = %e, "connection ended");
                }
            });
        }
    }

    async fn handle_connection(
        self: Arc<Self>,
        stream: fury_platform::Stream,
    ) -> anyhow::Result<()> {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();

        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Request>(&line) {
                Ok(req) => {
                    let id = req.id;
                    let method = req.method.clone();
                    match self.dispatch(&req.method, req.params).await {
                        Ok(value) => Response { id, ok: Some(value), err: None, code: None },
                        Err(e) => {
                            // Launches and stops also go to the log. Their answer
                            // is the only record of why a profile did not open,
                            // and a shell that stopped waiting drops it: a
                            // tester's log showed a team launch pass the exit
                            // check and then nothing at all, 27.09.2026.
                            if method.starts_with("profile.") {
                                tracing::warn!(method = %method, error = format!("{e:#}"), "refused");
                            }
                            Response {
                            id,
                            ok: None,
                            err: Some(e.to_string()),
                            code: e.downcast_ref::<Coded>().map(|c| c.code),
                            }
                        }
                    }
                }
                Err(e) => Response {
                    id: 0,
                    ok: None,
                    err: Some(format!("malformed request: {e}")),
                    code: None,
                },
            };
            let mut bytes = serde_json::to_vec(&response)?;
            bytes.push(b'\n');
            write.write_all(&bytes).await?;
        }
        Ok(())
    }

    /// The same dispatch the socket uses, for the local HTTP API.
    ///
    /// Deliberately the same and not a parallel surface: two implementations of
    /// "launch a profile" is one of them being separately wrong, and the one
    /// nobody exercises is the one that rots.
    pub async fn dispatch_public(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        self.dispatch(method, params).await
    }

    async fn dispatch(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        use serde_json::json;

        if matches!(method, "status" | "profile.launch") {
            self.exit_when_idle.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        match method {
            // The shell's in-app update stops the agent before it replaces the
            // files: on macOS the bundle is swapped under a running agent,
            // which would go on serving the old code beside the new shell until
            // the machine restarts (Windows' installer kills it, hooks.nsh).
            //
            // Refused while a profile is open. The agent holds its lock and
            // relays, and the shell asks the person to close them first; this
            // is the same rule, kept here too so no caller can skip it.
            // `when_idle`: the shell is quitting (macOS kept showing Fury as
            // "running in background" for as long as the agent it started was
            // alive, 10.10.2026). Nothing open: exit now. Profiles open: they
            // keep their agent, which exits once the last of them has closed
            // and pushed its bundle (start_reaper). Anything that uses the
            // agent again in the meantime -- the shell reopening, a launch,
            // MCP -- calls `status` or `profile.launch` and cancels that.
            "agent.shutdown" if params.get("when_idle").and_then(|v| v.as_bool()) == Some(true) => {
                if !self.idle().await {
                    self.exit_when_idle.store(true, std::sync::atomic::Ordering::SeqCst);
                    tracing::info!("the shell quit with profiles open; exiting after the last one");
                    return Ok(json!({ "stopping": false, "when_idle": true }));
                }
                tracing::info!("the shell quit and nothing is open; exiting");
                tokio::spawn(async {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    std::process::exit(0);
                });
                Ok(json!({ "stopping": true }))
            }

            "agent.shutdown" => {
                let open = self.running.lock().await.len();
                if open > 0 {
                    anyhow::bail!("{open} profile(s) are open; close them first");
                }
                tracing::info!("shutting down on request");
                // After the answer is written, not before: the caller waits for it.
                tokio::spawn(async {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    std::process::exit(0);
                });
                Ok(json!({ "stopping": true }))
            }

            "status" => {
                let explicit_core = std::env::var("FURY_CORE")
                    .ok()
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.exists());
                let (effective_core, integrity_problem) = match explicit_core {
                    Some(p) => (Some(p), None),
                    None => tokio::task::spawn_blocking(|| {
                        use crate::kernels::{verify_kernel_cached, KernelIntegrityStatus, DEFAULT_KERNEL_ID};

                        let Ok(verification) = verify_kernel_cached(DEFAULT_KERNEL_ID) else {
                            return (None, None);
                        };
                        match verification.status {
                            KernelIntegrityStatus::Verified => (
                                verification.binary_path.filter(|exe| crate::core_outdated(exe).is_none()),
                                None,
                            ),
                            KernelIntegrityStatus::MigrationRequired | KernelIntegrityStatus::Corrupted => {
                                (None, Some(verification))
                            }
                            KernelIntegrityStatus::NotInstalled => (None, None),
                        }
                    })
                    .await
                    .unwrap_or_default(),
                };
                let core_problem = integrity_problem.as_ref()
                    .and_then(|problem| problem.message.clone())
                    .or_else(crate::core_lookup_problem);
                let running = self.running.lock().await;
                Ok(json!({
                    "version": crate::app_version(),
                    "core": effective_core.as_ref().map(|p| p.display().to_string()),
                    // Installed but the wrong Chrome: what it is and what is
                    // needed, for the shell to say so in its own language.
                    "core_outdated": crate::core_binary()
                        .and_then(|exe| crate::core_outdated(&exe))
                        .map(|have| json!({ "have": have, "need": crate::CHROME_MAJOR })),
                    // The right Chrome, an older build of it. Not blocking:
                    // `have` is the release it came from, null when that was
                    // never recorded. See core_stale.
                    "core_stale": crate::core_binary()
                        .and_then(|exe| crate::core_stale(&exe))
                        .map(|have| json!({ "have": have, "need": crate::CORE_BUILD })),
                    // Why there is no core, when the reason is not "you have
                    // not installed one". The shell shows this verbatim: a
                    // stale FURY_CORE and a missing download need opposite
                    // actions, and "no browser found" describes both.
                    "core_problem": core_problem,
                    "core_integrity_status": integrity_problem.map(|problem| problem.status),
                    // Present always, not only while downloading: the shell
                    // needs to tell "never asked" from "finished" from "failed",
                    // and a field that appears and disappears makes that three
                    // states in two shapes.
                    "core_download": &*self.core_download.lock().await,
                    "core_dir": paths::core_dir().display().to_string(),
                    // So that "send me the log" is a path on the About screen
                    // rather than a question about where the application keeps
                    // its data on this operating system.
                    "log_file": paths::log_file().display().to_string(),
                    "running": running.keys().collect::<Vec<_>>(),
                    "data_dir": paths::data_dir().display().to_string(),
                    "system_isolation": self.system_isolation_status(),
                }))
            }

            "personas.list" => Ok(serde_json::to_value(crate::personas::catalogue())?),

            "projects.list" => Ok(serde_json::to_value(self.store.projects().await?)?),
            "projects.create" => {
                let name = str_param(&params, "name")?;
                let notes = params.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                Ok(json!({ "id": self.store.create_project(&name, notes).await? }))
            }
            "projects.rename" => {
                let id = str_param(&params, "id")?;
                let name = str_param(&params, "name")?;
                let notes = params.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                self.store.rename_project(&id, &name, notes).await?;
                Ok(json!({}))
            }
            "projects.delete" => {
                self.store.delete_project(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }

            // Download the browser and install it, because a person pressed a
            // button. Returns at once: the download is minutes and the shell
            // watches `core_download` in `status`.
            //
            // Nothing schedules this. See core_download.rs for why that
            // sentence is the whole design.
            "core.download" => {
                // A missing core, or one older than this agent expects. The
                // second is what the "Update the browser" bar asks for, and
                // until 0.2.22 it was refused here with "a core is already
                // installed" -- which the bar swallowed, so the button did
                // nothing at all from 0.2.16 on (found 09.10.2026, by pressing
                // it). A current core is still refused: replacing a working
                // browser is not what any button here means.
                if let Some(exe) = self.core() {
                    if crate::core_stale(&exe).is_none() {
                        anyhow::bail!("the installed browser is already the build this version needs");
                    }
                    // Files of a running browser cannot be moved on Windows,
                    // and on macOS a profile would keep the old engine open.
                    if !self.running.lock().await.is_empty() {
                        return Err(Coded {
                            code: "err.closeProfilesFirst",
                            message: "close the open profiles first; the browser they run is the one being replaced".into(),
                        }
                        .into());
                    }
                }
                crate::core_download::start(Arc::clone(&self.core_download));
                Ok(json!({ "started": true }))
            }
            // Same thing the shell shows in its bar, on its own, for the CLI
            // and for anybody polling without wanting the rest of `status`.
            "core.downloadStatus" => Ok(serde_json::to_value(&*self.core_download.lock().await)?),

            "proxies.list" => Ok(serde_json::to_value(self.store.proxies().await?)?),
            // How big is it, and how much of that is throwaway.
            //
            // Profiles reach hundreds of megabytes and until now nothing showed
            // it, so the only way to reclaim anything was to delete the profile
            // and the account with it.
            "profiles.usage" => {
                let id = str_param(&params, "id")?;
                let u = crate::usage::measure(&paths::profile_dir(&id))?;
                Ok(serde_json::to_value(u)?)
            }

            // Removes the caches and nothing else. The list is
            // bundle::SKIP_CACHES — the same one the sync uses, chosen by
            // measuring real profiles, and deliberately NOT containing
            // `Service Worker` or `Network Action Predictor`.
            //
            // Refused while the browser is open. Chromium holds these
            // directories, and on Windows removing a tree with a live handle in
            // it fails halfway — a half-deleted cache is worse than a full one,
            // and the operator would have no way to tell it happened.
            "profiles.trim" => {
                let id = str_param(&params, "id")?;
                if self.running.lock().await.contains_key(&id) {
                    anyhow::bail!("close the profile first — Chromium holds its cache open");
                }
                let t = crate::usage::trim(&paths::profile_dir(&id))?;
                Ok(serde_json::to_value(t)?)
            }

            // A .crx, by path. The agent reads it rather than the shell, for
            // the same reason install-core takes a path: whatever unpacks an
            // archive into a profile directory belongs on the side that owns
            // the profile directory.
            // Which Chromium-family browsers are on this machine, and what is
            // inside them. Discovery only — nothing is copied until asked.
            "import.browsers" => {
                Ok(serde_json::to_value(crate::import_browser::discover())?)
            }

            // Copy one of them into a profile that already exists.
            //
            // Deliberately NOT "create a profile and import into it". Profiles
            // are made one way — `profiles.upsert` — and a second creation path
            // is a second place deciding what a new profile looks like, which
            // is how one of them ends up without a persona or without a seed.
            // The shell creates it the ordinary way and then calls this.
            //
            // The result carries `cookies_skipped`, and the caller is expected
            // to SHOW it. Chrome's jar is encrypted with Chrome's own key from
            // the system keychain; copying it produces a file this core cannot
            // read, and Chromium's answer to an undecryptable jar is to discard
            // the rows rather than to complain. An import that quietly carried
            // it would report success and open signed out of everything.
            "import.profile" => {
                let id = str_param(&params, "profile_id")?;
                let source = str_param(&params, "path")?;

                if self.running.lock().await.contains_key(&id) {
                    anyhow::bail!("close the profile before importing into it");
                }
                if self.store.profile(&id).await?.is_none() {
                    anyhow::bail!("no profile {id}");
                }

                let report = crate::import_browser::import(
                    std::path::Path::new(&source),
                    &paths::profile_dir(&id).join("Default"),
                )?;
                Ok(serde_json::to_value(report)?)
            }

            // Other anti-detect browsers, through their APIs
            // (import_antidetect/). Reading only: the shell creates each
            // profile the ordinary way, as with `import.profile`, and hands
            // the cookies to `profile.cookies.import`. The token is a
            // parameter of each call and is kept nowhere.
            "import.vendor.list" | "import.vendor.profile" => {
                let vendor = crate::import_antidetect::Vendor::parse(&str_param(&params, "vendor")?)?;
                let access = crate::import_antidetect::Access {
                    token: params.get("token").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
                    base: params.get("base").and_then(|v| v.as_str()).map(str::to_string),
                };
                if method == "import.vendor.list" {
                    let profiles = crate::import_antidetect::list(vendor, &access).await?;
                    Ok(serde_json::to_value(profiles)?)
                } else {
                    let summary: crate::import_antidetect::Summary = serde_json::from_value(
                        params.get("profile").cloned().unwrap_or(serde_json::Value::Null),
                    )
                    .map_err(|e| anyhow::anyhow!("missing or malformed parameter \"profile\": {e}"))?;
                    let detail = crate::import_antidetect::profile(vendor, &access, &summary).await?;
                    Ok(serde_json::to_value(detail)?)
                }
            }

            // Named blocklists, shared between profiles. A profile names the
            // ones it wants; `profiles.upsert` carries the names.
            "blocklists.list" => {
                let dir = paths::blocklists_dir();
                let mut out = Vec::new();
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
                    files.sort();
                    for f in files {
                        if f.extension().and_then(|e| e.to_str()) != Some("txt") {
                            continue;
                        }
                        let name = f.file_stem().unwrap_or_default().to_string_lossy().to_string();
                        // Parsed rather than counted by lines: what matters is
                        // how many domains it will actually block, and a list
                        // is mostly comments.
                        let parsed = std::fs::read_to_string(&f)
                            .map(|t| crate::blocklist::Blocklist::parse(&t))
                            .unwrap_or_default();
                        out.push(json!({
                            "name": name,
                            "domains": parsed.len(),
                            "allow_only": parsed.is_allow_only(),
                            "local": parsed.is_local(),
                        }));
                    }
                }
                Ok(json!(out))
            }

            "blocklists.upsert" => {
                let name = str_param(&params, "name")?;
                let text = str_param(&params, "text")?;
                let file = blocklist_path(&name)?;
                std::fs::create_dir_all(paths::blocklists_dir())?;
                // Parsed before it is written, so a list that turns out to
                // contain nothing usable says so now rather than at the next
                // launch.
                let parsed = crate::blocklist::Blocklist::parse(&text);
                std::fs::write(&file, text)?;
                Ok(json!({ "name": name, "domains": parsed.len(), "allow_only": parsed.is_allow_only(), "local": parsed.is_local() }))
            }

            // The text as written, for the editor. A list is a file the
            // operator pasted; giving back the parsed set would lose their
            // comments and their order.
            "blocklists.read" => {
                let name = str_param(&params, "name")?;
                let file = blocklist_path(&name)?;
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                Ok(json!({ "name": name, "text": text }))
            }

            // Saved templates for the batch dialog (5.6). Stored whole in one
            // file: the shape is the dialog's, and a table for a dozen named
            // presets would be a schema for a form.
            "templates.list" => Ok(read_templates()),
            "templates.save" => {
                let mut list = read_templates().as_array().cloned().unwrap_or_default();
                let tpl = params.get("template").cloned().unwrap_or(serde_json::Value::Null);
                let name = tpl.get("name").and_then(|v| v.as_str()).map(str::trim).unwrap_or("").to_string();
                let name = name.as_str();
                if name.is_empty() {
                    anyhow::bail!("a template needs a name");
                }
                // Same name replaces: "save" on a preset that exists is an edit.
                list.retain(|t| t.get("name").and_then(|v| v.as_str()).map(str::trim) != Some(name));
                list.push(tpl);
                list.sort_by(|a, b| {
                    a.get("name").and_then(|v| v.as_str()).unwrap_or("")
                        .to_lowercase()
                        .cmp(&b.get("name").and_then(|v| v.as_str()).unwrap_or("").to_lowercase())
                });
                write_templates(&list)?;
                Ok(json!({ "saved": name }))
            }
            "templates.delete" => {
                let name = str_param(&params, "name")?;
                let mut list = read_templates().as_array().cloned().unwrap_or_default();
                list.retain(|t| t.get("name").and_then(|v| v.as_str()) != Some(name.as_str()));
                write_templates(&list)?;
                Ok(json!({ "deleted": true }))
            }

            "blocklists.delete" => {
                let name = str_param(&params, "name")?;
                let file = blocklist_path(&name)?;
                if file.is_file() {
                    std::fs::remove_file(&file)?;
                }
                Ok(json!({ "deleted": true }))
            }

            "extensions.install" => {
                let id = str_param(&params, "profile_id")?;
                let source = extension_source(&params)?;
                // Named by id, so installing the same extension twice replaces
                // it instead of accumulating directories that all claim the
                // same identity.
                let dir = paths::extensions_dir(&id).join(source.id());
                let installed = source.install(&dir)?;
                let mut out = serde_json::to_value(installed)?;
                out["key_source"] = json!(source.key_source());
                Ok(out)
            }

            "extensions.list" => {
                let id = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(crate::ext::installed(
                    &paths::extensions_dir(&id),
                ))?)
            }

            // Every extension in every profile on this machine, grouped by
            // extension id: the Extensions section asks "where is uBlock
            // installed", not "what does profile X have". Read from disk per
            // profile, like `extensions.list`, for the same reason it does.
            "extensions.list_all" => {
                // This machine's profiles, plus the team profiles the shell
                // names: (id, name) pairs, since only the shell knows them.
                let mut profiles: Vec<(String, String)> = self
                    .store
                    .profiles(None)
                    .await?
                    .into_iter()
                    .map(|p| (p.id, p.name))
                    .collect();
                if let Some(extra) = params.get("team").and_then(|v| v.as_array()) {
                    for t in extra {
                        if let (Some(id), Some(name)) = (t.get("id").and_then(|v| v.as_str()), t.get("name").and_then(|v| v.as_str())) {
                            // The id goes into a path; a team id is a UUID.
                            if !profiles.iter().any(|(p, _)| p == id) && uuid::Uuid::parse_str(id).is_ok() {
                                profiles.push((id.to_string(), name.to_string()));
                            }
                        }
                    }
                }
                let mut by_id: std::collections::BTreeMap<String, serde_json::Value> = Default::default();
                for (pid, pname) in &profiles {
                    for x in crate::ext::installed(&paths::extensions_dir(pid)) {
                        let entry = by_id.entry(x.id.clone()).or_insert_with(|| {
                            json!({ "id": x.id, "name": x.name, "version": x.version, "profiles": [] })
                        });
                        // The newest version wins the label; the row shows one
                        // name for one id.
                        if entry["version"].as_str().map(|v| v < x.version.as_str()).unwrap_or(true) {
                            entry["version"] = json!(x.version);
                            entry["name"] = json!(x.name);
                        }
                        entry["profiles"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({ "id": pid, "name": pname, "version": x.version }));
                    }
                }
                Ok(json!(by_id.into_values().collect::<Vec<_>>()))
            }

            // One .crx into many profiles. Each install is independent — a
            // profile that is open is skipped and named rather than failing the
            // batch, since the file on disk would change under a running
            // browser.
            "extensions.install_many" => {
                let ids: Vec<String> = params
                    .get("profile_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let source = extension_source(&params)?;
                let running = self.running.lock().await;
                let mut installed = Vec::new();
                let mut skipped = Vec::new();
                let mut about: Option<crate::ext::Installed> = None;
                for id in ids {
                    if running.contains_key(&id) {
                        skipped.push(json!({ "id": id, "reason": "open" }));
                        continue;
                    }
                    let dir = paths::extensions_dir(&id).join(source.id());
                    match source.install(&dir) {
                        Ok(x) => {
                            about.get_or_insert(x);
                            installed.push(id);
                        }
                        Err(e) => skipped.push(json!({ "id": id, "reason": e.to_string() })),
                    }
                }
                Ok(json!({
                    "extension": about.map(|x| json!({ "id": x.id, "name": x.name, "version": x.version })),
                    "installed": installed,
                    "skipped": skipped,
                    "key_source": source.key_source(),
                }))
            }

            // What the Extensions section offers by one click. The list is
            // shared/extensions/catalogue.json, baked into fury-shared.
            "extensions.catalogue" => Ok(serde_json::to_value(fury_shared::extensions::all())?),

            // Install by Web Store id into many profiles. The package is
            // fetched once per distinct proxy — through that proxy — and the
            // key inside it must derive the id that was asked for (webstore.rs
            // says why both). A profile that is open is skipped and named, as
            // in `install_many`.
            "extensions.install_from_store" => {
                let ext_id = str_param(&params, "ext_id")?;
                if !fury_shared::extensions::is_id(&ext_id) {
                    anyhow::bail!("{ext_id:?} is not an extension id");
                }
                let ids: Vec<String> = params
                    .get("profile_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let proxies = self.store.proxies().await?;
                // A team profile is not in this machine's store, and its proxy
                // lives on the server. The shell takes the profile's lock --
                // the server's own check that this person may change it --
                // opens the proxy credentials with the organisation key, and
                // passes the proxy here, exactly as it does for a launch.
                let inline: std::collections::HashMap<String, crate::store::Proxy> = params
                    .get("proxies")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| anyhow::anyhow!("proxies: {e}"))?
                    .unwrap_or_default();
                let running = self.running.lock().await;
                // Route → the package fetched along it, or why it could not be.
                let mut fetched: std::collections::HashMap<Option<String>, Result<Vec<u8>, String>> = Default::default();
                let mut installed = Vec::new();
                let mut skipped = Vec::new();
                let mut about: Option<crate::ext::Installed> = None;
                for id in ids {
                    if running.contains_key(&id) {
                        skipped.push(json!({ "id": id, "reason": "open" }));
                        continue;
                    }
                    let mut _gateway_lease = None;
                    let mut gateway_upstream = None;
                    let route = if let Some(proxy) = inline.get(&id) {
                        Some(proxy.url())
                    } else {
                        let Some(profile) = self.store.profile(&id).await? else {
                            skipped.push(json!({ "id": id, "reason": "no such profile" }));
                            continue;
                        };
                        let binding = self.store.get_gateway_binding(&id).await?;
                        if let Some(binding) = binding.as_ref().filter(|binding| binding.mode != "legacy") {
                            let result = async {
                                let mut req = self.build_gateway_bind_request(binding).await?;
                                req.profile_id = format!("__webstore__{}", uuid::Uuid::now_v7());
                                req.drift_interval_sec = None;
                                let lease = UnbindGatewayOnDrop {
                                    gw: Some(Arc::clone(&self.net_gateway)),
                                    profile_id: req.profile_id.clone(),
                                };
                                let bound = self.net_gateway.bind_profile(&req.profile_id, &req).await?;
                                Ok::<_, anyhow::Error>((bound.window_upstream()?, lease))
                            }.await;
                            match result {
                                Ok((upstream, lease)) => {
                                    let cache_key = format!("window:{}", lease.profile_id);
                                    _gateway_lease = Some(lease);
                                    gateway_upstream = Some(upstream);
                                    Some(cache_key)
                                }
                                Err(e) => {
                                    skipped.push(json!({ "id": id, "reason": format!("fetch:{e:#}") }));
                                    continue;
                                }
                            }
                        } else {
                            let route = profile.proxy_id.as_deref()
                                .and_then(|pid| proxies.iter().find(|p| p.id == pid))
                                .map(|p| p.url());
                            if route.is_none() && (profile.proxy_id.is_some() || !profile.allow_no_proxy) {
                                skipped.push(json!({ "id": id, "reason": "proxy_missing" }));
                                continue;
                            }
                            if route.is_none() {
                                match crate::client_net::resolve_window_upstream(
                                    &crate::client_net::current(),
                                    &self.store,
                                    &self.net_gateway,
                                )
                                .await
                                {
                                    Ok(resolved) => {
                                        if !matches!(resolved.upstream, crate::relay::Upstream::Direct) {
                                            gateway_upstream = Some(resolved.upstream);
                                            Some(resolved.fingerprint)
                                        } else {
                                            None
                                        }
                                    }
                                    Err(e) => {
                                        skipped.push(json!({ "id": id, "reason": format!("fetch:{e:#}") }));
                                        continue;
                                    }
                                }
                            } else {
                                route
                            }
                        }
                    };
                    if !fetched.contains_key(&route) {
                        let download = async {
                            let upstream = match gateway_upstream {
                                Some(upstream) => Some(upstream),
                                None => route.as_deref().map(crate::parse_upstream).transpose()?,
                            };
                            crate::webstore::fetch(&ext_id, upstream).await
                        }.await;
                        let got = match download {
                            Ok(bytes) => match crate::ext::parse(&bytes) {
                                Ok(parsed) if parsed.id == ext_id => Ok(bytes),
                                Ok(parsed) => Err(format!("id_mismatch:{}", parsed.id)),
                                Err(e) => Err(e.to_string()),
                            },
                            Err(e) => Err(format!("fetch:{e:#}")),
                        };
                        fetched.insert(route.clone(), got);
                    }
                    match &fetched[&route] {
                        Err(reason) => skipped.push(json!({ "id": id, "reason": reason })),
                        Ok(bytes) => {
                            let dir = paths::extensions_dir(&id).join(&ext_id);
                            match crate::ext::install(bytes, &dir) {
                                Ok(x) => {
                                    about.get_or_insert(x);
                                    installed.push(id);
                                }
                                Err(e) => skipped.push(json!({ "id": id, "reason": e.to_string() })),
                            }
                        }
                    }
                }
                Ok(json!({
                    "extension": about.map(|x| json!({ "id": x.id, "name": x.name, "version": x.version })),
                    "installed": installed,
                    "skipped": skipped,
                    "routes": fetched.len(),
                }))
            }

            "extensions.remove" => {
                let profile = str_param(&params, "profile_id")?;
                let ext = str_param(&params, "id")?;
                // Joined from a component that has to look like an id, so a
                // caller cannot walk out of the directory with "../".
                if ext.len() != 32 || !ext.bytes().all(|c| (b'a'..=b'p').contains(&c)) {
                    anyhow::bail!("{ext:?} is not an extension id");
                }
                let dir = paths::extensions_dir(&profile).join(&ext);
                if dir.is_dir() {
                    std::fs::remove_dir_all(&dir)?;
                }
                Ok(json!({ "removed": true }))
            }

            // One profile's extension, signed in, into others: the extension
            // and its storage are copied, so the copies are logged in wherever
            // the source is. ext::copy_with_state says what was measured.
            //
            // Every browser involved must be closed: LevelDB copied from under
            // a running browser is a snapshot of half a write, and one copied
            // into a running browser is overwritten on its next flush.
            //
            // A team profile takes two more rules, both about the launch that
            // follows, which pulls the server's bundle and writes it over this
            // directory file by file (bundle::unpack):
            //   - it must already be on this machine (`held`). Otherwise that
            //     first pull writes the server's copy of the same LevelDB over
            //     ours, and two databases mixed file by file are one corrupt
            //     database.
            //   - it is marked unsynced at the version it holds. The next launch
            //     then keeps the local copy if nobody uploaded since, and if
            //     somebody did, moves ours aside whole and takes theirs whole --
            //     never the mix. The next close uploads the copy as usual.
            "extensions.copy_with_state" => {
                let from = str_param(&params, "from_profile_id")?;
                let ext_id = str_param(&params, "ext_id")?;
                let ids: Vec<String> = params
                    .get("profile_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                // Ids go into paths: a local id is the store's, a team id must
                // look like the UUID it is.
                let is_known = |id: &str| uuid::Uuid::parse_str(id).is_ok();
                if !is_known(&from) {
                    anyhow::bail!("{from:?} is not a profile id");
                }
                // False copies the extension without its storage (ext::copy):
                // the profile editor's "from another profile", for a persona
                // that must not share the source's login.
                let with_state = params.get("with_state").and_then(|v| v.as_bool()).unwrap_or(true);
                let running = self.running.lock().await;
                // The source's files do not change while it runs; its storage does.
                if with_state && running.contains_key(&from) {
                    anyhow::bail!("source_open");
                }
                let source = paths::profile_dir(&from);
                let mut installed = Vec::new();
                let mut skipped = Vec::new();
                let mut about: Option<crate::ext::Installed> = None;
                for id in ids {
                    if id == from {
                        continue;
                    }
                    if !is_known(&id) {
                        skipped.push(json!({ "id": id, "reason": "not a profile id" }));
                        continue;
                    }
                    if running.contains_key(&id) {
                        skipped.push(json!({ "id": id, "reason": "open" }));
                        continue;
                    }
                    let team_held = if self.store.profile(&id).await?.is_some() {
                        None
                    } else {
                        match crate::unsynced::held(&id) {
                            Some(v) => Some(v),
                            None => {
                                skipped.push(json!({ "id": id, "reason": "not_here" }));
                                continue;
                            }
                        }
                    };
                    match crate::ext::copy(&source, &paths::profile_dir(&id), &ext_id, with_state) {
                        Ok(x) => {
                            // An existing marker already names the version this
                            // copy grew from; replacing it would forget a session
                            // that never reached the server.
                            if let Some(v) = team_held.filter(|_| with_state) {
                                if crate::unsynced::base(&id).is_none() {
                                    crate::unsynced::mark(&id, v);
                                }
                            }
                            about.get_or_insert(x);
                            installed.push(id);
                        }
                        // Not installed in the source is the same answer for
                        // every target; the batch stops rather than repeating it.
                        Err(e) if e.to_string() == "not_installed" => anyhow::bail!("not_installed"),
                        Err(e) => skipped.push(json!({ "id": id, "reason": format!("{e:#}") })),
                    }
                }
                Ok(json!({
                    "extension": about.map(|x| json!({ "id": x.id, "name": x.name, "version": x.version })),
                    "installed": installed,
                    "skipped": skipped,
                }))
            }

            // Saved proxies whose secrets read back blank, and asking the
            // keychain again. See Vault::retry.
            "vault.status" | "vault.retry" => {
                let available = if method == "vault.retry" {
                    // Off the runtime: the keychain may put up a dialog and
                    // block until it is answered.
                    let vault = std::sync::Arc::clone(self.store.vault_handle());
                    tokio::task::spawn_blocking(move || vault.retry()).await?
                } else {
                    self.store.vault_available()
                };
                Ok(json!({ "available": available, "unreadable": self.store.unreadable_proxies().await? }))
            }

            "proxies.upsert" => {
                let proxy: Proxy = serde_json::from_value(params)?;
                Ok(json!({ "id": self.store.upsert_proxy(&proxy).await? }))
            }
            // A pasted block from a supplier.
            //
            // Parsed line by line, and every line reported back with its own
            // number and its own error — a block of two hundred with three bad
            // lines should save a hundred and ninety-seven and say which three.
            // Silently dropping the three is how an operator later finds
            // profiles pointing at nothing.
            //
            // Nothing is checked against the network here. Two hundred proxy
            // checks is two hundred round trips through two hundred different
            // exits, which takes minutes; the operator can select and check
            // afterwards, and a proxy that saves is not a proxy that works.
            "proxies.importMany" => {
                let text = str_param(&params, "text")?;
                let prefix = params
                    .get("name_prefix")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();

                let mut saved = Vec::new();
                let mut rejected = Vec::new();
                for (line_no, parsed) in fury_shared::proxy_list::parse_block(&text) {
                    match parsed {
                        Ok(p) => {
                            // The name has to be unique enough to pick out of a
                            // list. host:port is what a person recognises, and
                            // the prefix is there for "acme batch 3".
                            let name = if prefix.is_empty() {
                                format!("{}:{}", p.host, p.port)
                            } else {
                                format!("{prefix} {}:{}", p.host, p.port)
                            };
                            let proxy = Proxy {
                                id: String::new(),
                                name,
                                kind: p.scheme.clone(),
                                host: p.host.clone(),
                                port: p.port,
                                username: p.username.clone(),
                                password: p.password.clone(),
                                last_country: None,
                                last_ip: None,
                                last_timezone: None,
                                last_location: None,
                                rotate_url: None,
                                checker_url: None,
                            };
                            match self.store.upsert_proxy(&proxy).await {
                                Ok(id) => saved.push(json!({
                                    "id": id,
                                    "line": line_no,
                                    "host": p.host,
                                    "port": p.port,
                                    // Shown back before anything is used: the
                                    // difference between host:port:user:pass and
                                    // user:pass:host:port is invisible in the
                                    // result and expensive when guessed wrong.
                                    "shape": format!("{:?}", p.shape),
                                })),
                                Err(e) => rejected.push(
                                    json!({ "line": line_no, "error": e.to_string() }),
                                ),
                            }
                        }
                        Err(e) => rejected.push(json!({
                            "line": line_no,
                            "error": e.message,
                            // A stable name for the reason, so the desktop can
                            // say it in the operator's own language rather than
                            // printing an English sentence beside a Russian
                            // interface.
                            "code": e.code,
                        })),
                    }
                }
                Ok(json!({ "saved": saved, "rejected": rejected }))
            }

            // Which protocol a pasted `host:port:user:pass` speaks. Talks only
            // to the address the operator just pasted, and without the
            // credentials — see `relay::sniff_kind`.
            "proxies.sniff" => {
                let host = str_param(&params, "host")?;
                let port = params
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p > 0)
                    .ok_or_else(|| anyhow::anyhow!("missing parameter \"port\""))?;
                let kind = crate::relay::sniff_kind(host.trim(), port).await;
                tracing::info!(kind, "sniffed a pasted proxy's protocol");
                Ok(json!({ "kind": kind }))
            }

            // Does this exit actually work, and where does it come out?
            //
            // The one place the agent talks to a third party, and only when
            // someone presses the button. It has to: the exit IP is by
            // definition something only the far end can report. The service is
            // configurable for exactly that reason — an operator who does not
            // want to tell ipinfo.io that this proxy exists can point
            // FURY_IP_CHECK at their own.
            "proxies.check" => {
                let mut url = str_param(&params, "url")?;
                let stored = if url.is_empty() {
                    let id = str_param(&params, "id")?;
                    Some(self.store.proxy(&id).await?.ok_or_else(|| anyhow::anyhow!("no such proxy"))?)
                } else {
                    None
                };
                if let Some(proxy) = &stored {
                    url = proxy.url();
                }
                let upstream = crate::parse_upstream(&url)?;
                // Parsed first so a malformed proxy string fails here rather
                // than as an opaque transport error thirty seconds later.
                tracing::info!(?upstream, "checking proxy");

                // A local MMDB path in the checker field (issue #4), or by
                // default the fetched DB-IP file (geodb.rs): the exit IP
                // still comes from the far end, geo from the file.
                let checker_url = params
                    .get("checker_url")
                    .and_then(|v| v.as_str())
                    .filter(|url| !url.trim().is_empty())
                    .or_else(|| stored.as_ref().and_then(|proxy| proxy.checker_url.as_deref()));
                let checker = crate::geoip::checker(checker_url);
                let endpoint = checker.endpoint.clone();

                // Through the relay a profile uses, not reqwest's own SOCKS5
                // client: see `relay::via`. Short timeout: a proxy that takes
                // longer than this to answer is not one anybody wants to
                // browse through.
                let via = crate::relay::via(upstream.clone(), std::time::Duration::from_secs(15)).await?;

                let started = std::time::Instant::now();
                let sent = via.client().get(&endpoint).send().await;
                let body: serde_json::Value = match sent {
                    // The relay says an upstream failure with a 502. Over
                    // https that is a failed CONNECT and an Err below; over a
                    // plain http checker it is a response, and was taken for
                    // a pass with no IP: a fake proxy that refused the login
                    // "passed" (13.10.2026).
                    Ok(res) if res.status() == reqwest::StatusCode::BAD_GATEWAY => {
                        let (code, error) = check_failure(&upstream, &endpoint, None).await;
                        return Ok(json!({
                            "ok": false,
                            "error": error,
                            "error_code": code,
                            "suggested_kind": serde_json::Value::Null,
                        }));
                    }
                    Ok(res) => {
                        let status = res.status().as_u16();
                        let text = res.text().await.unwrap_or_default();
                        match crate::geoip::exit_ip(status, &text) {
                            Ok((body, _)) => body,
                            // The proxy carried the request; the checker did
                            // not say which exit it came from (issue 39).
                            Err(why) => {
                                tracing::warn!(status, why = %why, "the IP checker answered without an IP");
                                return Ok(json!({
                                    "ok": false,
                                    "error": why.to_string(),
                                    "error_code": "noIp",
                                    // The checker's own words, for the
                                    // interface's translated sentence.
                                    "error_detail": why.short(),
                                    "suggested_kind": serde_json::Value::Null,
                                }));
                            }
                        }
                    }
                    Err(e) => {
                        // Before reporting silence, find out whether the far
                        // end is simply being addressed in the wrong protocol.
                        // Measured 22.09.2026 on a mobile HTTP proxy saved as
                        // socks5: the check sat for its full fifteen seconds
                        // and then said "did not answer in time", which is true
                        // and sends the operator to their provider. The proxy
                        // was fine.
                        let suggested = crate::diagnose::speaks_instead(
                            &url,
                            checker_url,
                        )
                        .await;
                        if let Some(kind) = suggested {
                            tracing::info!(kind, "the proxy answers on another protocol");
                        }
                        let (code, error) = check_failure(&upstream, &endpoint, Some(&e)).await;
                        return Ok(json!({
                            "ok": false,
                            "error": error,
                            // For the interface's own sentence; `error` stays
                            // the fallback, and the log.
                            "error_code": code,
                            // A protocol this address does answer on. The
                            // interface offers it as a button; absent when the
                            // other family is no better.
                            "suggested_kind": suggested,
                        }))
                    }
                };

                // Remembered, so a profile that follows its exit does not pay
                // for this round trip again at launch. With a local database
                // the file wins per field and the checker is the fallback.
                let exit = crate::geoip::overlay(&body, &checker);
                if let Some(e) = &exit.db_error {
                    // The operator's own file: say so here, where the path
                    // was typed. The fetched one: the checker's answer stands.
                    if !checker.bundled {
                        return Ok(json!({
                            "ok": false,
                            "error": e,
                            "suggested_kind": serde_json::Value::Null,
                        }));
                    }
                    tracing::warn!(error = %e, "the geo database was not used for this check");
                }
                if let Some(id) = params.get("id").and_then(|v| v.as_str()) {
                    let _ = self
                        .store
                        .record_exit(
                            id,
                            exit.ip.as_deref(),
                            exit.country.as_deref(),
                            exit.timezone.as_deref(),
                            exit.location.as_deref(),
                        )
                        .await;
                }

                Ok(json!({
                    "ok": true,
                    "ip": exit.ip,
                    "country": exit.country,
                    "city": exit.city,
                    "timezone": exit.timezone,
                    "org": body.get("org"),
                    // ipinfo.io's country when the database places the exit
                    // elsewhere: where the server physically stands.
                    "checker_country": exit.checker_country,
                    "ms": started.elapsed().as_millis() as u64,
                }))
            }

            // The check, step by step, with the first failure named. See
            // diagnose.rs for why "could not connect" was not enough.
            "proxies.diagnose" => {
                // Either the URL as typed, or the id of a stored proxy — a row
                // in the profile list knows the id and not the password, and
                // the password belongs here, not in the interface.
                let stored = match params.get("id").and_then(|v| v.as_str()) {
                    Some(id) => self.store.proxies().await?.into_iter().find(|p| p.id == id),
                    None => None,
                };
                let url = match params.get("url").and_then(|v| v.as_str()).filter(|u| !u.trim().is_empty()) {
                    Some(u) => u.to_string(),
                    None => stored
                        .as_ref()
                        .map(|p| p.url())
                        .ok_or_else(|| anyhow::anyhow!("missing parameter \"url\" (or an \"id\" of a stored proxy)"))?,
                };
                let checker_owned = params
                    .get("checker_url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| stored.as_ref().and_then(|p| p.checker_url.clone()));
                let report = crate::diagnose::run(&url, checker_owned.as_deref()).await;
                // Remember a good exit the same way `check` does.
                if report.ok {
                    if let Some(id) = params.get("id").and_then(|v| v.as_str()) {
                        let _ = self
                            .store
                            .record_exit(
                                id,
                                report.exit.ip.as_deref(),
                                report.exit.country.as_deref(),
                                report.exit.timezone.as_deref(),
                                None,
                            )
                            .await;
                    }
                }
                Ok(serde_json::to_value(report)?)
            }

            // Ask the provider for a new exit.
            //
            // Rotating residential and mobile proxies are sold with a link that
            // does this, and an operator who has to leave the app to curl it
            // will forget to — then wonder why two profiles share an IP. The
            // request goes out *through* the proxy being rotated, because
            // providers key rotation to the session that asks.
            "proxies.rotate" => {
                let id = str_param(&params, "id")?;
                let proxy = self
                    .store
                    .proxy(&id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("no such proxy"))?;

                let rotate = proxy
                    .rotate_url
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!("this proxy has no rotation link")
                    })?;

                // Through a relay of our own, which stops when `_relay` goes at
                // the end of this arm: reqwest cannot reach a WireGuard peer, and
                // reads a password holding `#` or `/` as the end of the login.
                let (route, _relay) = crate::relay::loopback(crate::parse_upstream(&proxy.url())?).await?;
                let client = reqwest::Client::builder()
                    .proxy(reqwest::Proxy::all(&route)?)
                    .timeout(std::time::Duration::from_secs(30))
                    .build()?;

                // Codes, not sentences: the shell says them in the operator's
                // language (px.rotateRefused / px.rotateFailed). The request
                // error itself is not passed on, since reqwest can quote the
                // link, and the link carries the provider's API key.
                match client.get(rotate).send().await {
                    Ok(res) if res.status().is_success() => {
                        // The provider has rotated by now, whatever the store
                        // says: a failed write must not report the rotation as
                        // failed. The old exit is cleared so nothing shows it as
                        // current; launch resolves the exit again anyway.
                        if let Err(e) = self.store.record_exit(&id, None, None, None, None).await {
                            tracing::warn!(proxy = %id, error = %e, "rotated, but the old exit could not be cleared");
                        }
                        Ok(json!({ "ok": true, "status": res.status().as_u16() }))
                    }
                    Ok(res) => Ok(json!({
                        "ok": false,
                        "status": res.status().as_u16(),
                        "error_code": "rotateRefused",
                        "error": format!("The provider refused the rotation (HTTP {})", res.status().as_u16()),
                    })),
                    Err(_) => Ok(json!({
                        "ok": false,
                        "error_code": "rotateFailed",
                        "error": "The rotation link could not be reached through this proxy",
                    })),
                }
            }

            "proxies.delete" => {
                self.store.delete_proxy(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }

            "profiles.list" => {
                // No project_id means every profile on this machine. That is
                // the Profiles view and the ordinary case; a project narrows it.
                let project = params.get("project_id").and_then(|v| v.as_str());
                let mut profiles = self.store.profiles(project).await?;
                // try_wait here as well as in the reaper: the shell asks for
                // this list the instant a window closes, and answering "open"
                // for two seconds is the difference between the interface
                // feeling alive and feeling stuck.
                //
                // Asked, never removed. Removing a dead entry here took it away
                // from the reaper, whose `stop` is what pushes a team profile's
                // session and releases its lock; see `impl Drop for Running`.
                let running: std::collections::HashSet<String> = self
                    .running
                    .lock()
                    .await
                    .iter_mut()
                    .filter_map(|(id, entry)| {
                        matches!(entry.child.try_wait(), Ok(None)).then(|| id.clone())
                    })
                    .collect();
                let rotating = self.store.rotating_proxy_ids().await?;
                // The list is the only place the shell learns what is open, so
                // the answer has to come from the supervisor rather than from a
                // flag in the database that a crash would leave stale.
                let out: Vec<serde_json::Value> = profiles
                    .drain(..)
                    .map(|p| {
                        let mut v = serde_json::to_value(&p).unwrap_or_default();
                        v["running"] = json!(running.contains(&p.id));
                        if let Some(proxy) = &p.proxy {
                            v["proxy"]["has_rotation"] = json!(rotating.contains(&proxy.id));
                        }
                        v
                    })
                    .collect();
                Ok(serde_json::to_value(out)?)
            }
            "profiles.upsert" => {
                let mut profile: Profile = serde_json::from_value(params)?;

                // The persona is checked HERE rather than only at launch.
                //
                // `launch` already refuses an inconsistent one, and that is the
                // backstop — but it means the operator finds out when they
                // click open, after the profile is made, named and filed. A
                // persona that cannot exist is a property of the profile, so
                // the moment to say so is while it is being written.
                //
                // An unknown id is refused for the same reason: it is a profile
                // that will never open, and storing it is storing a fault.
                let persona = crate::personas::load(&profile.persona_id).map_err(|_| {
                    anyhow::anyhow!(
                        "no persona {:?} — `personas.list` has the ones that exist",
                        profile.persona_id
                    )
                })?;
                if let Err(errs) = persona.validate() {
                    anyhow::bail!(
                        "persona {} is inconsistent and a profile using it would \
                         stand out:\n  {}",
                        persona.id,
                        errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n  ")
                    );
                }
                // An empty id is a profile being made; one with an id is being
                // edited and keeps the machine it has.
                if profile.id.is_empty() {
                    profile.overrides.settle_for_new_profile(&persona);
                }
                // Same reasoning for the hand-set fields: a combination that
                // cannot exist is said now, not at the first launch.
                if let Err(errs) = profile.overrides.apply(&persona, &crate::personas::all()) {
                    anyhow::bail!(
                        "these machine settings describe a machine that does not exist:\n  {}",
                        errs.join("\n  ")
                    );
                }

                Ok(json!({ "id": self.store.upsert_profile(&profile).await? }))
            }
            // Make many at once. The one-at-a-time dialog is fine for a first
            // profile and useless for the two hundredth, which is the number
            // people actually run.
            //
            // Every profile gets its OWN seed and its own persona roll. That is
            // the whole safety property: the seed drives the canvas, audio and
            // geometry noise, so two profiles sharing one would produce
            // byte-identical fingerprints and link the accounts to each other
            // permanently — the exact failure this product exists to prevent,
            // committed two hundred times in one click. `upsert_profile`
            // generates the seed when it sees zero; nothing here supplies one.
            //
            // Sharing a persona between profiles is fine and is not the same
            // thing. A persona describes a machine millions of people own.
            "profiles.createMany" => {
                let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
                if !(1..=500).contains(&count) {
                    anyhow::bail!(
                        "count must be between 1 and 500 — 500 profiles is already more \
                         than a person can supervise, and a typo in this field should not \
                         fill the database"
                    );
                }
                let template: Profile = serde_json::from_value(
                    params.get("template").cloned().unwrap_or(serde_json::Value::Null),
                )
                .map_err(|e| anyhow::anyhow!("template is not a profile: {e}"))?;

                // "Shop {n}" numbers from 1. Without a placeholder the names are
                // suffixed, because two hundred profiles called the same thing
                // is a list nobody can work in.
                let pattern = params
                    .get("name_pattern")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let pattern = if pattern.is_empty() {
                    if template.name.trim().is_empty() { "Profile {n}".to_string() }
                    else { format!("{} {{n}}", template.name.trim()) }
                } else if pattern.contains("{n}") {
                    pattern
                } else {
                    format!("{pattern} {{n}}")
                };

                // Absent means "spread them over this computer's OS's machines
                // by how common each is" — see catalogue::pick_weighted_on.
                let pick_persona = template.persona_id.trim().is_empty();

                let mut made = Vec::new();
                let mut failed = Vec::new();
                for i in 1..=count {
                    let mut p = template.clone();
                    p.id = String::new();
                    p.fp_seed = 0;
                    p.name = pattern.replace("{n}", &i.to_string());
                    if pick_persona {
                        p.persona_id = fury_shared::catalogue::pick_weighted_on(
                            rand::random(),
                            fury_shared::catalogue::host_os(),
                        )
                        .id;
                    }
                    if let Ok(persona) = crate::personas::load(&p.persona_id) {
                        p.overrides.settle_for_new_profile(&persona);
                    }
                    match self.store.upsert_profile(&p).await {
                        Ok(id) => made.push(id),
                        // Partial success is the normal outcome of a loop over a
                        // database, and reporting only the count would leave an
                        // operator guessing which of the two hundred to redo.
                        Err(e) => failed.push(json!({ "n": i, "error": e.to_string() })),
                    }
                }
                Ok(json!({ "created": made, "failed": failed }))
            }

            // Copy a profile's setup without copying its identity.
            //
            // The line this feature lives or dies on: a clone that copies the
            // seed is not a second account, it is the same machine twice. The
            // canvas, audio and client-rects noise all derive from the seed, so
            // two profiles sharing one are byte-identical to every detector that
            // reads a canvas — which is every one of them. The accounts are then
            // linked for as long as they exist, and nothing about the interface
            // would have suggested it.
            //
            // So the seed is regenerated, and the browser data is not copied
            // either: cookies and local storage ARE the logged-in account, and a
            // clone that carried them would be two windows on one account rather
            // than two accounts. What is copied is the setup a person spent time
            // on — persona, proxy, timezone, languages, tags, notes, start URLs.
            //
            // The proxy IS shared, deliberately. Two profiles behind one exit is
            // a normal household; the operator can reassign afterwards, and
            // silently leaving the copy with no proxy would produce a profile
            // that refuses to launch for a reason nobody wrote down.
            // A different fingerprint for the same profile. Everything a site
            // has tied to the old one — canvas hash, audio hash, geometry —
            // stops matching, which is the point, and also why this is refused
            // while the browser is open: half a session on each seed is the
            // one thing worse than either.
            // This machine as a persona. Launches the installed Chrome at the
            // probe, converts, validates, returns — sends nothing. See capture.rs.
            // Synchronised windows. See mirror.rs for the design; here only the
            // plumbing: which running browsers join, and how the ones that are
            // not running get started with the debugging port the mirror needs.
            "mirror.start" => {
                let ids: Vec<String> = params
                    .get("profile_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                if ids.len() < 2 {
                    anyhow::bail!("a synchronised group needs at least two profiles");
                }
                if let Some(t) = params.get("typing").and_then(|v| v.as_bool()) {
                    self.mirror.typing.store(t, std::sync::atomic::Ordering::Relaxed);
                }
                let mut joined = Vec::new();
                let mut refused = Vec::new();
                for id in ids {
                    // Open without the port: the mirror cannot reach it, and
                    // relaunching a browser somebody is working in is not
                    // ours to do. Say so and let them close it.
                    let open_without_cdp = {
                        let running = self.running.lock().await;
                        running.get(&id).map(|r| r.ws_endpoint.is_none()).unwrap_or(false)
                    };
                    if open_without_cdp {
                        refused.push(json!({ "id": id, "reason": "open_without_cdp" }));
                        continue;
                    }
                    let is_running = self.running.lock().await.contains_key(&id);
                    if !is_running {
                        if let Err(e) = self.launch(&id, None, None, None, None, None, true, false, false).await {
                            refused.push(refusal(&id, &e));
                            continue;
                        }
                    }
                    let (ws, name) = {
                        let running = self.running.lock().await;
                        let ws = running.get(&id).and_then(|r| r.ws_endpoint.clone());
                        (ws, self.store.profiles(None).await?.into_iter().find(|p| p.id == id).map(|p| p.name).unwrap_or_else(|| id.clone()))
                    };
                    match ws {
                        Some(ws) => match self.mirror.join(&id, &name, &ws).await {
                            Ok(()) => joined.push(id),
                            Err(e) => refused.push(refusal(&id, &e)),
                        },
                        None => refused.push(json!({ "id": id, "reason": "no debugging port after launch" })),
                    }
                }
                Ok(json!({ "joined": joined, "refused": refused, "status": self.mirror.status().await }))
            }

            // Warming: visit a list of sites in a profile so it has been
            // somewhere. See warm.rs for what it does and does not do.
            "warm.start" => {
                let ids: Vec<String> = params
                    .get("profile_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let plan: crate::warm::Plan = serde_json::from_value(
                    params.get("plan").cloned().unwrap_or(serde_json::Value::Null),
                )
                .map_err(|e| anyhow::anyhow!("plan: {e}"))?;
                let mut started = Vec::new();
                let mut refused = Vec::new();
                for id in ids {
                    let open_without_cdp = {
                        let running = self.running.lock().await;
                        running.get(&id).map(|r| r.ws_endpoint.is_none()).unwrap_or(false)
                    };
                    if open_without_cdp {
                        refused.push(json!({ "id": id, "reason": "open_without_cdp" }));
                        continue;
                    }
                    let is_running = self.running.lock().await.contains_key(&id);
                    if !is_running {
                        if let Err(e) = self.launch(&id, None, None, None, None, None, true, false, false).await {
                            refused.push(refusal(&id, &e));
                            continue;
                        }
                    }
                    let ws = self.running.lock().await.get(&id).and_then(|r| r.ws_endpoint.clone());
                    // A team profile is not in the store; the shell that
                    // opened it passes its name.
                    let name = match params.get("names").and_then(|n| n.get(&id)).and_then(|v| v.as_str()) {
                        Some(n) => n.to_string(),
                        None => self.store.profiles(None).await?.into_iter().find(|p| p.id == id).map(|p| p.name).unwrap_or_else(|| id.clone()),
                    };
                    let Some(ws) = ws else {
                        refused.push(json!({ "id": id, "reason": "no debugging port after launch" }));
                        continue;
                    };
                    match self.start_warm(&id, &name, &ws, plan.clone()).await {
                        Ok(()) => started.push(id),
                        Err(e) => refused.push(refusal(&id, &e)),
                    }
                }
                Ok(json!({ "started": started, "refused": refused }))
            }

            "warm.status" => Ok(serde_json::to_value(self.warmer.status().await)?),

            "warm.stop" => {
                let id = str_param(&params, "id")?;
                Ok(json!({ "stopping": self.warmer.stop(&id).await }))
            }

            "warm.clear" => {
                self.warmer.clear_finished().await;
                Ok(json!({ "cleared": true }))
            }

            "warm.defaults" => Ok(json!({ "urls": crate::warm::DEFAULT_URLS })),

            // Bookmark sets: folders of links given to many profiles, written
            // into each at its next launch. See bookmarks.rs.
            "bookmarks.list" => {
                let book = crate::bookmarks::Book::load(paths::bookmarks_file());
                Ok(json!({ "sets": book.live() }))
            }
            "bookmarks.save" => {
                let set: crate::bookmarks::Set = serde_json::from_value(params.get("set").cloned().unwrap_or_default())
                    .map_err(|e| anyhow::anyhow!("bookmark set: {e}"))?;
                let mut book = crate::bookmarks::Book::load(paths::bookmarks_file());
                Ok(json!({ "id": book.save(set)? }))
            }
            "bookmarks.delete" => {
                let id = str_param(&params, "id")?;
                let mut book = crate::bookmarks::Book::load(paths::bookmarks_file());
                Ok(json!({ "deleted": book.delete(&id)? }))
            }

            // Farming: warm-ups on a schedule, over days. See farm.rs.
            "farm.list" => {
                let farms = self.farms.lock().await;
                Ok(json!({ "now_ms": chrono::Utc::now().timestamp_millis(), "farms": farms.list }))
            }
            "farm.create" => {
                let spec: crate::farm::Spec = serde_json::from_value(params.get("spec").cloned().unwrap_or_default())
                    .map_err(|e| anyhow::anyhow!("plan: {e}"))?;
                let mut targets: Vec<crate::farm::Target> =
                    serde_json::from_value(params.get("targets").cloned().unwrap_or_default())
                        .map_err(|e| anyhow::anyhow!("profiles: {e}"))?;
                // A local profile's clock is known here, and may have changed
                // since the shell's list was drawn.
                let local = self.store.profiles(None).await?;
                let proxies = self.store.proxies().await?;
                for t in targets.iter_mut().filter(|t| t.is_local()) {
                    if let Some(p) = local.iter().find(|p| p.id == t.id) {
                        t.name = p.name.clone();
                        let exit = p.proxy.as_ref().and_then(|x| proxies.iter().find(|q| q.id == x.id)).and_then(|q| q.last_timezone.clone());
                        t.timezone = p.timezone.clone().or(exit).or(t.timezone.take());
                    }
                }
                let id = self.farms.lock().await.create(spec, targets, chrono::Utc::now().timestamp_millis().max(0) as u64)?;
                Ok(json!({ "id": id }))
            }
            "farm.delete" => {
                let id = str_param(&params, "id")?;
                Ok(json!({ "deleted": self.farms.lock().await.delete(&id) }))
            }
            "farm.pause" => {
                let id = str_param(&params, "id")?;
                let paused = params.get("paused").and_then(|v| v.as_bool()).unwrap_or(true);
                Ok(json!({ "found": self.farms.lock().await.pause(&id, paused) }))
            }
            "farm.due" => {
                let open = self.open_ids().await;
                Ok(serde_json::to_value(self.farms.lock().await.due(chrono::Utc::now(), &open))?)
            }
            "farm.claim" => {
                let (farm, profile) = (str_param(&params, "farm_id")?, str_param(&params, "profile_id")?);
                let open = self.open_ids().await;
                let plan = self.farms.lock().await.claim(&farm, &profile, chrono::Utc::now(), &open)?;
                Ok(serde_json::to_value(plan)?)
            }
            "farm.fail" => {
                let (farm, profile) = (str_param(&params, "farm_id")?, str_param(&params, "profile_id")?);
                let error = params.get("error").and_then(|v| v.as_str()).unwrap_or("could not start");
                self.farms.lock().await.fail(&farm, &profile, error);
                Ok(json!({ "ok": true }))
            }
            "farm.stage_applied" => {
                let (farm, profile) = (str_param(&params, "farm_id")?, str_param(&params, "profile_id")?);
                self.farms.lock().await.stage_applied(&farm, &profile);
                Ok(json!({ "ok": true }))
            }

            "mirror.stop" => {
                self.mirror.stop().await;
                Ok(json!({ "stopped": true }))
            }

            "mirror.status" => Ok(serde_json::to_value(self.mirror.status().await)?),

            "mirror.typing" => {
                let on = params.get("on").and_then(|v| v.as_bool()).unwrap_or(true);
                self.mirror.typing.store(on, std::sync::atomic::Ordering::Relaxed);
                Ok(json!({ "typing": on }))
            }

            "persona.capture" => {
                let captured = crate::capture::run().await.map_err(anyhow::Error::msg)?;
                Ok(serde_json::to_value(captured)?)
            }

            "profiles.reseed" => {
                let id = str_param(&params, "id")?;
                if self.running.lock().await.contains_key(&id) {
                    anyhow::bail!("close the profile first — a fingerprint must not change mid-session");
                }
                let seed = self.store.reseed_profile(&id).await?;
                Ok(json!({ "id": id, "fp_seed": seed }))
            }

            "profiles.clone" => {
                let id = str_param(&params, "id")?;
                let source = self
                    .store
                    .profile(&id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("no such profile"))?;

                let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(1);
                if !(1..=500).contains(&count) {
                    anyhow::bail!("count must be between 1 and 500");
                }

                let mut made = Vec::new();
                let mut failed = Vec::new();
                for i in 1..=count {
                    let mut p = source.clone();
                    p.id = String::new();
                    // Regenerated by upsert_profile. Explicit rather than
                    // inherited: this zero is the whole safety property.
                    p.fp_seed = 0;
                    p.last_opened_at = None;
                    p.name = match params.get("name").and_then(|v| v.as_str()) {
                        Some(pattern) if pattern.contains("{n}") => {
                            pattern.replace("{n}", &i.to_string())
                        }
                        Some(pattern) if count == 1 => pattern.to_string(),
                        Some(pattern) => format!("{pattern} {i}"),
                        None if count == 1 => format!("{} copy", source.name),
                        None => format!("{} copy {i}", source.name),
                    };
                    // A copy is a new machine, so it starts the way a new one
                    // does. A memory set on the source was copied above and stays.
                    if let Ok(persona) = crate::personas::load(&p.persona_id) {
                        p.overrides.settle_for_new_profile(&persona);
                    }
                    match self.store.upsert_profile(&p).await {
                        Ok(new_id) => made.push(new_id),
                        Err(e) => failed.push(json!({ "n": i, "error": e.to_string() })),
                    }
                }
                Ok(json!({ "created": made, "failed": failed }))
            }

            "profiles.move" => {
                let ids: Vec<String> = params
                    .get("ids")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .ok_or_else(|| anyhow::anyhow!("missing parameter \"ids\""))?;
                // Absent or null means "out of every project", which is a
                // destination like any other, not a missing argument.
                let project = params.get("project_id").and_then(|v| v.as_str());
                Ok(json!({ "moved": self.store.move_profiles(&ids, project).await? }))
            }
            "profiles.delete" => {
                self.store.delete_profile(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }

            // What a profile will claim to be, before it exists.
            //
            // The competition builds a fingerprint from independent dropdowns —
            // pick a user agent here, a GPU renderer there — which lets anyone
            // assemble a machine that cannot exist: a macOS user agent with an
            // NVIDIA renderer, a 15px Windows scrollbar on a Mac. Those are not
            // weaker disguises, they are *signals*: no real device looks like
            // that, so the combination itself is the tell. Deriving from a
            // measured persona and showing the result before saving is the
            // difference between choosing a device and inventing one.
            "profile.preview" => {
                let mut base = crate::personas::load(&str_param(&params, "persona_id")?)?;
                // "As the machine has it" names what this Mac will report.
                crate::personas::fit_to_host(&mut base, false);
                let catalogue = crate::personas::all();
                let mut overrides: fury_shared::overrides::MachineOverrides = params
                    .get("overrides")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()?
                    .unwrap_or_default();
                // The dialog of a profile not saved yet has to show what saving
                // it will store, not the persona's own value.
                let is_new = params.get("is_new").and_then(|v| v.as_bool()).unwrap_or(false);
                if is_new {
                    overrides.settle_for_new_profile(&base);
                }
                // What the pickers may offer for this machine, answered with the
                // preview so the dialog never lists a value for the wrong OS.
                let options = fury_shared::overrides::options_for(&base, &catalogue);
                // An override that makes an impossible machine is shown, not
                // hidden: the preview falls back to the persona as it is and
                // lists the problems, and Save stays disabled on them.
                let (mut persona, override_problems) = match overrides.apply(&base, &catalogue) {
                    Ok(p) => (p, Vec::new()),
                    Err(errs) => (base.clone(), errs),
                };
                crate::personas::fit_to_host(&mut persona, overrides.cores.is_some());
                let seed = params.get("fp_seed").and_then(|v| v.as_i64()).unwrap_or(1);
                let languages: Vec<String> = params
                    .get("languages")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_else(|| vec!["en-US".into(), "en".into()]);
                let mut ctx = fury_shared::persona::ProfileContext {
                    timezone: params
                        .get("timezone")
                        .and_then(|v| v.as_str())
                        .unwrap_or("UTC")
                        .to_string(),
                    // The preview is what the profile WILL claim, so it resolves
                    // the UI locale exactly as the launch does. A preview that
                    // showed a different locale from the launch would be worse
                    // than no preview: it is read as a check that passed.
                    ui_locale: fury_shared::locale::ui_locale_for(
                        languages.first().map(|s| s.as_str()),
                    ),
                    // The preview has no proxy to ask, so it cannot know where
                    // the profile will come out. Showing a position here would
                    // be showing one the launch may not use.
                    geolocation: None,
                    languages,
                    chrome_major: crate::CHROME_MAJOR,
                    chrome_full_version: crate::CHROME_FULL_VERSION.to_string(),
                };

                overrides.apply_context(&mut ctx);

                let mut problems: Vec<String> = persona
                    .validate()
                    .err()
                    .map(|errs| errs.iter().map(|e| e.to_string()).collect())
                    .unwrap_or_default();
                problems.extend(override_problems);

                let mut cfg = persona.derive_core_config(seed.max(1) as u64, &ctx);
                overrides.apply_config(&mut cfg);
                let get = |path: &str| -> serde_json::Value {
                    path.split('.')
                        .try_fold(&cfg, |n, part| n.get(part))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null)
                };
                let real_screen = get("screen.size").as_str() == Some("real");

                // The raw value is what sites read and stays as it is; on
                // Windows it is not the release (7.0.0 is Windows 10 1809),
                // so the release is named beside it. "Windows 7.0.0" alone
                // read as a bug (13.10.2026).
                let client_hints = {
                    let platform = get("clientHints.platform").as_str().unwrap_or("").to_string();
                    let version = get("clientHints.platformVersion").as_str().unwrap_or("").to_string();
                    let release = if platform == "Windows" {
                        fury_shared::persona::windows_release_name(&version)
                            .map(|r| format!(" ({r})"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    format!(
                        "{platform} {version}{release} · {} · {}-bit",
                        get("clientHints.architecture").as_str().unwrap_or(""),
                        get("clientHints.bitness").as_str().unwrap_or("")
                    )
                };
                Ok(json!({
                    "user_agent": get("navigator.userAgent"),
                    "platform": get("navigator.platform"),
                    "languages": get("navigator.languages"),
                    "timezone": get("locale.timezone"),
                    "hardware_concurrency": get("navigator.hardwareConcurrency"),
                    "device_memory": get("navigator.deviceMemory"),
                    // Null when the profile reports the monitor it runs on
                    // (overrides::MONITOR_KEYS): the panel says so instead of
                    // showing the persona's size, which nothing reports.
                    "screen": (!real_screen).then(|| format!(
                        "{}×{}",
                        get("screen.width").as_i64().unwrap_or(0),
                        get("screen.height").as_i64().unwrap_or(0)
                    )),
                    "gpu_vendor": get("gpu.webglParams.UNMASKED_VENDOR_WEBGL"),
                    "gpu_renderer": get("gpu.webglParams.UNMASKED_RENDERER_WEBGL"),
                    "client_hints_platform": get("clientHints.platform"),
                    // The rest of what a page can read, so the panel shows
                    // what the persona claims rather than a tenth of it. A
                    // competitor lists 25 rows here; ours were 10, and a
                    // reader concluded there were 10 things spoofed (docs/12,
                    // audit of 12.09.2026).
                    "chrome_version": get("clientHints.fullVersion"),
                    "client_hints": client_hints,
                    "avail": (!real_screen).then(|| format!(
                        "{}×{}",
                        get("screen.availWidth").as_i64().unwrap_or(0),
                        get("screen.availHeight").as_i64().unwrap_or(0)
                    )),
                    "device_pixel_ratio": get("screen.devicePixelRatio"),
                    "color_depth": get("screen.colorDepth"),
                    "max_touch_points": get("navigator.maxTouchPoints"),
                    "webgpu": match (get("gpu.webgpu.vendor").as_str(), get("gpu.webgpu.architecture").as_str()) {
                        (Some(v), Some(a)) => serde_json::Value::String(format!("{v} · {a}")),
                        _ => serde_json::Value::Null,
                    },
                    "webgl_extensions": get("gpu.webglExtensions").as_array().map(|a| a.len()).unwrap_or(0),
                    "audio_sample_rate": get("audio.sampleRate"),
                    "voices": get("speech.voices").as_array().map(|a| a.len()),
                    "media_devices": match get("mediaDevices") {
                        serde_json::Value::Null => serde_json::Value::Null,
                        m => serde_json::Value::String(format!(
                            "{} mic · {} cam · {} out",
                            m.get("audioInputCount").and_then(|v| v.as_u64()).unwrap_or(0),
                            m.get("videoInputCount").and_then(|v| v.as_u64()).unwrap_or(0),
                            m.get("audioOutputCount").and_then(|v| v.as_u64()).unwrap_or(0)
                        )),
                    },
                    "ui_locale": get("locale.locale"),
                    "webrtc": get("webrtc.ipHandlingPolicy"),
                    "js_heap_gb": get("engine.jsHeapSizeLimit").as_f64().map(|b| (b / 1073741824.0 * 10.0).round() / 10.0),
                    "persona_source": persona.source,
                    "persona_weight": persona.weight,
                    "fonts": get("fonts").as_array().map(|a| a.len()).unwrap_or(0),
                    // Named individually rather than as one "noise: on": these
                    // are independent streams, and a profile with canvas noise
                    // off is a materially different thing from one with it on.
                    "noise": {
                        "canvas": !get("noise.canvasSeed").is_null(),
                        "audio": !get("noise.audioSeed").is_null(),
                        "client_rects": !get("noise.clientRectsSeed").is_null(),
                    },
                    "problems": problems,
                    "options": options,
                    // A Mac persona on a Mac names this Mac's chip whatever is
                    // picked (issue #56), so the dialog says so instead of
                    // offering a card the launch would not claim.
                    "host_chip": (base.os.name == "macOS").then(crate::personas::host_chip).flatten(),
                    "geolocation": get("geolocation"),
                    // The persona's own values, so a picker can say what
                    // "as the machine has it" means.
                    "base": {
                        "screen": [base.screen.width, base.screen.height],
                        "device_pixel_ratio": base.screen.device_pixel_ratio,
                        "cores": base.cpu.cores,
                        "memory_gb": if is_new { overrides.memory_gb.unwrap_or(base.memory_gb) } else { base.memory_gb },
                        "gpu": base.gpu.webgl_renderer,
                    },
                }))
            }

            "projects.export" => {
                let id = str_param(&params, "id")?;
                let dest = std::path::PathBuf::from(str_param(&params, "path")?);
                let passphrase = str_param(&params, "passphrase")?;
                let with_data = params
                    .get("with_data")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);

                // Nothing may be open: a browser writes its cookie jar on its
                // own schedule, so exporting a running profile copies a
                // half-written database that restores as a logged-out account.
                {
                    let running = self.running.lock().await;
                    let live = self.store.profiles(Some(&id)).await?;
                    if live.iter().any(|p| running.contains_key(&p.id)) {
                        anyhow::bail!(
                            "close the profiles in this project first — a browser writes its \
                             cookies on its own schedule, and copying them while it runs \
                             produces a profile that restores logged out"
                        );
                    }
                }

                let bytes = crate::transfer::export_project(
                    &self.store, &id, &dest, &passphrase, with_data, paths::profile_dir,
                )
                .await?;
                Ok(json!({ "path": dest.display().to_string(), "bytes": bytes }))
            }

            "projects.import" => {
                let src = std::path::PathBuf::from(str_param(&params, "path")?);
                let passphrase = str_param(&params, "passphrase")?;
                let (project_id, count) = crate::transfer::import_project(
                    &self.store, &src, &passphrase, paths::profile_dir,
                )
                .await?;
                Ok(json!({ "project_id": project_id, "profiles": count }))
            }

            // Seal a profile into a bundle, and open one back.
            //
            // Here before sync needs it, and reachable on its own, because the
            // encryption is the part that has to be right: a sync layer built
            // on top of an untested seal would be discovered wrong by a server
            // holding readable cookies.
            // Cookies out, and cookies in.
            //
            // Both go through the browser rather than through its SQLite file —
            // see cookies.rs for why the file is not readable out-of-browser on
            // Windows at all, and why a badly written row costs a whole site's
            // session rather than one cookie.
            //
            // A closed profile is opened for the exchange and closed again.
            // Deliberately the ordinary launch and the ordinary stop, not a
            // quiet side path: in team mode the launch pulls the bundle and
            // takes the lock, and the stop packs and pushes. An import that
            // spawned its own browser would skip all four, and the cookies
            // would be on this machine and nowhere else.
            "profile.cookies.export" | "profile.cookies.import" => {
                let id = str_param(&params, "id")?;
                let importing = method.ends_with("import");

                let incoming: Vec<serde_json::Value> = if importing {
                    let raw = params
                        .get("cookies")
                        .ok_or_else(|| anyhow::anyhow!("missing parameter \"cookies\""))?;
                    serde_json::from_value(raw.clone())
                        .map_err(|e| anyhow::anyhow!("cookies must be a JSON array: {e}"))?
                } else {
                    Vec::new()
                };

                let open = {
                    let running = self.running.lock().await;
                    if let Some(r) = running.get(&id) {
                        if !importing && (r.restrictions.lock_data_export || r.restrictions.deny_cdp) {
                            return Err(Coded {
                                code: "err.exportDenied",
                                message: "当前团队授权禁止导出该环境的 Cookie 或数据。".into(),
                            }
                            .into());
                        }
                        if importing && r.restrictions.deny_cdp {
                            return Err(Coded {
                                code: "err.cdpDenied",
                                message: "当前团队授权禁止通过调试接口写入 Cookie。".into(),
                            }
                            .into());
                        }
                    }
                    running.get(&id).and_then(|r| r.ws_endpoint.clone())
                };

                let (ws, opened_here) = match open {
                    Some(ws) => (ws, false),
                    None => {
                        if self.running.lock().await.contains_key(&id) {
                            anyhow::bail!(
                                "this profile is open without a debugging port, so its cookies \
                                 cannot be reached. Close it and try again, or launch it with \
                                 CDP enabled"
                            );
                        }
                        let out = self.launch(&id, None, None, None, None, None, true, false, false).await?;
                        let ws = out
                            .get("ws_endpoint")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "the browser started but never wrote a debugging endpoint, so \
                                     there is nothing to read cookies through"
                                )
                            })?;
                        (ws, true)
                    }
                };

                let result = if importing {
                    crate::cookies::import(&ws, &incoming).await.map(|r| {
                        json!({
                            "imported": r.accepted,
                            // Named rather than buried: a session cookie does
                            // not survive the profile closing, and this call
                            // closes it.
                            "session_only": r.session_only,
                            "skipped": r.skipped,
                        })
                    })
                } else {
                    crate::cookies::export(&ws)
                        .await
                        .map(|c| json!({ "cookies": c }))
                };

                // Closed whatever happened. A browser left running because the
                // import failed is a locked profile nobody else can open, and
                // the operator has no reason to know it is there.
                if opened_here {
                    if let Err(e) = self.stop(&id).await {
                        tracing::warn!(error = %e, "could not close the profile after a cookie exchange");
                    }
                }
                result
            }

            "profile.pack" => {
                let id = str_param(&params, "id")?;
                {
                    let running = self.running.lock().await;
                    if let Some(entry) = running.get(&id) {
                        if entry.restrictions.lock_data_export {
                            return Err(Coded {
                                code: "err.exportDenied",
                                message: "当前团队授权禁止打包或导出该环境的数据。".into(),
                            }
                            .into());
                        }
                        anyhow::bail!(
                            "close the profile first — a browser writes its cookie jar on its \
                             own schedule, and a bundle taken mid-run restores logged out"
                        );
                    }
                }
                let sealed = crate::bundle::pack(
                    &paths::profile_dir(&id),
                    &crate::bundle::Sealer::Machine(self.store.vault()),
                )?;
                let out = paths::data_dir().join("bundles");
                std::fs::create_dir_all(&out)?;
                let path = out.join(format!("{id}.bundle"));
                std::fs::write(&path, &sealed.bytes)?;
                Ok(json!({
                    "path": path.display().to_string(),
                    "bytes": sealed.bytes.len(),
                    "sha256": sealed.sha256,
                    "wrapped_key": sealed.wrapped_key,
                }))
            }

            // Send a profile that lives on this machine to a team server.
            //
            // The half only the agent can do. A local profile's browser data is
            // sealed under the MACHINE key -- deliberately, nothing else needs
            // to open it -- and a copy on the server has to be sealed under the
            // key derived from the organisation key, or the colleague it was
            // uploaded for cannot open it. Both keys are here and in no other
            // process: the machine key never leaves the vault, and the shell
            // hands down the one profile subkey rather than the organisation
            // key it came from.
            //
            // The profile must be closed, for the same reason profile.pack
            // insists: a browser writes its cookie jar on its own schedule, and
            // a bundle taken mid-run restores logged out.
            "profile.uploadTo" => {
                let id = str_param(&params, "id")?;
                let remote_id = str_param(&params, "remote_id")?;
                let key_hex = str_param(&params, "key")?;
                let lock_token = str_param(&params, "lock_token")?;
                let server = crate::sync::Server {
                    url: str_param(&params, "url")?,
                    token: str_param(&params, "token")?,
                };

                {
                    let running = self.running.lock().await;
                    if running.contains_key(&id) {
                        anyhow::bail!(
                            "close the profile first — a browser writes its cookie jar on its \
                             own schedule, and a bundle taken mid-run restores logged out"
                        );
                    }
                }

                let mut key = [0u8; 32];
                let raw = (0..key_hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16))
                    .collect::<Result<Vec<u8>, _>>()
                    .map_err(|_| anyhow::anyhow!("the profile key is not hex"))?;
                if raw.len() != 32 {
                    anyhow::bail!("the profile key is not 32 bytes");
                }
                key.copy_from_slice(&raw);

                // The cookies first. They are under this machine's key, and
                // packed as they are they would arrive unreadable, which the
                // colleague's browser answers by deleting them. See rekey.rs.
                //
                // Refused when it cannot be done, not sent anyway: a profile
                // that stays here intact can be sent tomorrow, and one that
                // arrived signed out has already been saved that way.
                let dir = paths::profile_dir(&id);
                let rekeyed = match crate::rekey::jar(&dir) {
                    Some(jar) if crate::rekey::census(&dir.join(&jar)).await?.machine_bound > 0 => {
                        let profile = self
                            .store
                            .profile(&id)
                            .await?
                            .ok_or_else(|| anyhow::anyhow!("no such profile"))?;
                        let (config, ui_locale) = quiet_config(&profile)?;
                        let binary = self.core().ok_or_else(|| {
                            anyhow::anyhow!(
                                "this profile's cookies have to be converted before they can \
                                 leave this machine, and that needs the browser, which is not \
                                 installed. Download it and send the profile again"
                            )
                        })?;
                        let core = crate::rekey::Core {
                            binary: &binary,
                            config: &config,
                            ui_locale: &ui_locale,
                        };
                        crate::rekey::rekey(
                            &dir,
                            &core,
                            fury_shared::keys::os_crypt_key(&key, &remote_id),
                        )
                        .await
                        .map_err(|e| {
                            anyhow::anyhow!(
                                "the profile was not sent: its cookies could not be converted \
                                 for the team ({e:#}). Nothing was changed on this machine"
                            )
                        })?
                    }
                    _ => None,
                };
                let swaps = rekeyed.as_ref().map(|r| r.swaps(&dir)).unwrap_or_default();

                let sealed = crate::bundle::pack_with(
                    &dir,
                    &crate::bundle::Sealer::Shared {
                        key,
                        vault: Some(self.store.vault()),
                    },
                    &swaps,
                )?;

                // base_version 0: this profile has never been on that server,
                // so there is no version to be behind. A conflict here would
                // mean somebody else uploaded to the same fresh id, which is
                // worth failing on rather than overwriting.
                let version = server
                    .push_bundle(&remote_id, &sealed.bytes, &sealed.wrapped_key, &sealed.sha256, 0, &lock_token, None)
                    .await?;

                Ok(json!({
                    "bytes": sealed.bytes.len(),
                    "version": version,
                    "cookies_converted": rekeyed.as_ref().map(|r| r.read - r.refused),
                    "cookies_refused": rekeyed.as_ref().map(|r| r.refused),
                }))
            }

            "profile.unpack" => {
                let id = str_param(&params, "id")?;
                let path = std::path::PathBuf::from(str_param(&params, "path")?);
                let wrapped_key = str_param(&params, "wrapped_key")?;
                let files = crate::bundle::unpack(
                    &std::fs::read(&path)?,
                    &wrapped_key,
                    &crate::bundle::Sealer::Machine(self.store.vault()),
                    &paths::profile_dir(&id),
                )?;
                Ok(json!({ "files": files }))
            }

            "profiles.trash" => {
                // Carries `running: false` explicitly. Nothing in the trash can
                // be open, but the shell reads one shape for both listings, and
                // a field that is merely usually absent is a field that breaks
                // something later.
                let rows = self.store.deleted_profiles().await?;
                let out: Vec<serde_json::Value> = rows
                    .into_iter()
                    .map(|p| {
                        let mut v = serde_json::to_value(&p).unwrap_or_default();
                        v["running"] = json!(false);
                        v
                    })
                    .collect();
                Ok(serde_json::to_value(out)?)
            }
            "profiles.restore" => {
                self.store.restore_profile(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }
            "profiles.purge" => {
                let id = str_param(&params, "id")?;
                self.store.purge_profile(&id, &paths::profile_dir(&id)).await?;
                Ok(json!({}))
            }

            "profile.launch" => {
                let server: Option<crate::sync::Server> = params
                    .get("server")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?;
                let lock_token = params
                    .get("lock_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                // Present for a team profile, whose record lives on the
                // server rather than in this machine's store.
                let inline: Option<Profile> = params
                    .get("profile")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?;
                let restrictions: Option<fury_shared::rbac::LaunchRestrictions> = params
                    .get("restrictions")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?;
                // Hex, because it is a key and hex is what the rest of this
                // protocol uses for one. Absent means "use this machine's
                // vault", which is what a local profile wants.
                let team = key_param(&params, "profile_key")?
                    .map(|profile_key| -> anyhow::Result<TeamKeys> {
                        Ok(TeamKeys {
                            profile_key,
                            // From a shell older than carried cookie keys: the
                            // derivation it would have made, which is right until
                            // the organisation's first rotation.
                            cookie_key: key_param(&params, "cookie_key")?,
                            key_generation: params
                                .get("key_generation")
                                .and_then(|v| v.as_i64())
                                .map(|g| g as i32),
                        })
                    })
                    .transpose()?;
                // Off unless asked for. A debugging port nobody requested is a
                // way into the browser nobody is watching.
                let cdp = params.get("cdp").and_then(|v| v.as_bool()).unwrap_or(false);
                let background = params.get("background").and_then(|v| v.as_bool()).unwrap_or(false);
                let force = params.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                self.launch(
                    &str_param(&params, "id")?,
                    server,
                    lock_token,
                    inline,
                    team,
                    restrictions,
                    cdp,
                    background,
                    force,
                )
                .await
            }
            "profile.stop" => self.stop(&str_param(&params, "id")?).await,

            // The page of an open profile, for an assistant over MCP. See
            // browse.rs. Only a profile this agent opened with the debugging
            // port has one to drive; anything else is refused with a reason
            // the assistant can act on.
            "page.navigate" | "page.read" | "page.click" | "page.type" | "page.press" | "page.scroll"
            | "page.upload" | "page.screenshot" => {
                let id = str_param(&params, "id")?;
                let (ws, background, deny_cdp) = {
                    let mut running = self.running.lock().await;
                    // A browser that has gone is not open, and its entry stays
                    // for the reaper to tear down (see profiles.list).
                    let alive = running
                        .get_mut(&id)
                        .is_some_and(|entry| matches!(entry.child.try_wait(), Ok(None)));
                    match running.get(&id).filter(|_| alive) {
                        None => {
                            return Err(Coded {
                                code: "err.pageNotOpen",
                                message: "this profile is not open. Start it with fury_start_profile first".into(),
                            }
                            .into())
                        }
                        Some(r) => (r.ws_endpoint.clone(), r.background, r.restrictions.deny_cdp),
                    }
                };
                if deny_cdp {
                    return Err(Coded {
                        code: "err.cdpDenied",
                        message: "当前团队授权禁止启用调试接口（CDP），无法驱动页面自动化。".into(),
                    }
                    .into());
                }
                let Some(ws) = ws else {
                    return Err(Coded {
                        code: "err.pageNoCdp",
                        message: "this profile was opened without the automation port (from the Fury window, \
                                  for instance), so its page cannot be driven. Close it with fury_stop_profile \
                                  and start it again with fury_start_profile"
                            .into(),
                    }
                    .into());
                };
                crate::browse::dispatch(method, &ws, &params, background).await
            }

            "credentials.list" => {
                let profile_id = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(self.store.credentials(&profile_id).await?)?)
            }
            "credentials.upsert" => {
                let c: crate::store::Credential = serde_json::from_value(params)?;
                Ok(json!({ "id": self.store.upsert_credential(&c).await? }))
            }
            "credentials.delete" => {
                self.store.delete_credential(&str_param(&params, "id")?).await?;
                Ok(json!({ "deleted": true }))
            }

            // The code for one login, now.
            //
            // Generated here rather than in the shell, and the seed never
            // leaves this process: the webview is a browser engine, and a
            // secret that reaches it is a secret in a heap somebody can dump.
            // The shell receives six digits and how long they last.
            "credentials.code" => {
                let id = str_param(&params, "id")?;
                let profile_id = str_param(&params, "profile_id")?;
                let cred = self
                    .store
                    .credentials(&profile_id)
                    .await?
                    .into_iter()
                    .find(|c| c.id == id)
                    .ok_or_else(|| anyhow::anyhow!("no such login"))?;
                let raw = cred
                    .totp
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("this login has no two-factor seed"))?;
                let totp = fury_shared::totp::Totp::parse(raw)?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                Ok(json!({
                    "code": totp.code_at(now),
                    "seconds_remaining": totp.seconds_remaining(now),
                    // The next one as well. An operator watching two seconds
                    // tick down does not have to wait to know what to paste,
                    // and a code handed over with two seconds left is a login
                    // that fails for a reason nobody blames on the clock.
                    "next": totp.code_at(now + totp.seconds_remaining(now)),
                }))
            }

            // -----------------------------------------------------------------
            // sing-box gateway / subscription pool / chain binding
            // -----------------------------------------------------------------
            "gateway.status" => Ok(serde_json::to_value(self.net_gateway.status().await)?),
            "gateway.start" => Ok(serde_json::to_value(self.net_gateway.start_and_status().await?)?),
            "gateway.stop" => {
                {
                    let running = self.running.lock().await;
                    for entry in running.values() {
                        if entry.via_gateway {
                            entry.relay.shutdown();
                        }
                    }
                }
                Ok(serde_json::to_value(self.net_gateway.stop().await?)?)
            }
            "gateway.activeProfiles" => Ok(serde_json::to_value(self.net_gateway.list_active_profiles().await?)?),
            "gateway.tripProfile" => {
                let profile_id = str_param(&params, "profile_id")?;
                let reason = params.get("reason").and_then(|v| v.as_str()).unwrap_or("operator tripped circuit");
                let res = self.net_gateway.trip_profile(&profile_id, reason).await?;
                if let Some(entry) = self.running.lock().await.get(&profile_id) {
                    if entry.via_gateway {
                        entry.relay.revoke_active_sessions();
                    }
                }
                Ok(res)
            }
            "gateway.resetProfile" => {
                let profile_id = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(self.net_gateway.reset_profile(&profile_id).await?)?)
            }
            "gateway.probeBinding" => {
                let mode = params.get("mode").and_then(|v| v.as_str()).unwrap_or("direct_node");
                let primary_id = str_param(&params, "primary_node_id")?;
                let landing_node_id = params
                    .get("landing_node_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string);
                let landing_proxy_id = params
                    .get("landing_proxy_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string);
                let routing_policy = params
                    .get("routing_policy")
                    .and_then(|v| v.as_str())
                    .unwrap_or("strict_global")
                    .to_string();
                let bypass_domains: Vec<String> = params
                    .get("bypass_domains")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let profile_id = params
                    .get("profile_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string);

                let net_cfg = crate::client_net::current();
                let probe_url = crate::client_net::primary_probe_url(&net_cfg);

                if mode != "chain" {
                    let node = self
                        .store
                        .subscription_node(&primary_id)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("未找到节点: {primary_id}"))?;
                    let outbound: serde_json::Value = serde_json::from_str(&node.outbound_json)
                        .map_err(|e| anyhow::anyhow!("节点配置损坏: {e}"))?;
                    let target = crate::net_gateway::ParsedGatewayNode {
                        node_uid: node.node_uid,
                        subscription_id: node.subscription_id.unwrap_or_default(),
                        name: node.name,
                        protocol: node.protocol,
                        server: node.server,
                        port: node.port,
                        outbound,
                        status: node.status,
                        latency_ms: node.latency_ms,
                        exit_ip: node.exit_ip.unwrap_or_default(),
                        exit_country: String::new(),
                        exit_country_code: node.country_code.unwrap_or_default(),
                        exit_city: String::new(),
                        exit_timezone: node.timezone.unwrap_or_default(),
                        udp_supported: node.udp_supported,
                    };
                    let resp = self
                        .net_gateway
                        .probe_nodes(&crate::net_gateway::GatewayProbeRequest {
                            nodes: &[target],
                            probe_url: Some(&probe_url),
                            timeout_ms: Some(12000),
                            concurrency: Some(1),
                        })
                        .await?;
                    self.store.update_node_probe_results(&resp.results).await?;
                    if let Some(r) = resp.results.into_iter().next() {
                        if r.success {
                            if let (Some(pid), Some(exit)) = (profile_id.as_deref(), r.exit_profile.as_ref()) {
                                if let Ok(Some(mut existing)) = self.store.get_gateway_binding(pid).await {
                                    if existing.expected_ip.as_deref().unwrap_or("").is_empty() {
                                        existing.expected_ip = Some(exit.ip.clone());
                                        existing.expected_country = (!exit.country_code.is_empty())
                                            .then(|| exit.country_code.clone());
                                        let _ = self.store.upsert_gateway_binding(&existing).await;
                                    }
                                }
                            }
                        }
                        return Ok(gateway_probe_json(
                            r.success,
                            (!r.error.is_empty()).then_some(r.error),
                            Some(r.latency_ms),
                            r.udp_supported,
                            r.exit_profile.as_ref(),
                        ));
                    }
                    return Ok(gateway_probe_json(false, Some("未收到探针结果".into()), None, false, None));
                }

                let tmp_id = format!("__probe__{}", uuid::Uuid::now_v7());
                let tmp_row = crate::store::ProfileGatewayBindingRow {
                    profile_id: tmp_id.clone(),
                    mode: "chain".to_string(),
                    primary_node_id: Some(primary_id),
                    landing_node_id,
                    landing_proxy_id,
                    routing_policy,
                    bypass_domains,
                    expected_ip: None,
                    expected_country: None,
                    strict_unique_ip: false,
                    check_ip_change: false,
                    check_country_change: false,
                    auto_trip_on_drift: false,
                    updated_at: String::new(),
                };
                let mut req = self.build_gateway_bind_request(&tmp_row).await?;
                req.block_on_ip_change = false;
                req.block_on_country_change = false;
                req.skip_initial_probe = false;
                req.probe_url = Some(probe_url);

                let started = std::time::Instant::now();
                let res = self.net_gateway.bind_profile(&tmp_id, &req).await;
                self.net_gateway.unbind_profile_if_running(&tmp_id).await;
                let latency_ms = started.elapsed().as_millis() as i64;

                match res {
                    Ok(bound) => {
                        if let (Some(pid), Some(exit)) = (profile_id.as_deref(), bound.exit_profile.as_ref()) {
                            if let Ok(Some(mut existing)) = self.store.get_gateway_binding(pid).await {
                                if existing.expected_ip.as_deref().unwrap_or("").is_empty() {
                                    existing.expected_ip = Some(exit.ip.clone());
                                    existing.expected_country = (!exit.country_code.is_empty())
                                        .then(|| exit.country_code.clone());
                                    let _ = self.store.upsert_gateway_binding(&existing).await;
                                }
                            }
                        }
                        Ok(gateway_probe_json(
                            true,
                            None,
                            Some(latency_ms),
                            bound.udp_supported,
                            bound.exit_profile.as_ref(),
                        ))
                    }
                    Err(e) => Ok(gateway_probe_json(
                        false,
                        Some(format!("{e:#}")),
                        Some(latency_ms),
                        false,
                        None,
                    )),
                }
            }

            "subscriptions.list" => Ok(serde_json::to_value(self.store.subscriptions().await?)?),
            "subscriptions.upsert" => {
                let id = params.get("id").and_then(|v| v.as_str());
                let name = str_param(&params, "name")?;
                let url = str_param(&params, "url")?;
                let format = params.get("format").and_then(|v| v.as_str());
                let auto_min = params.get("auto_update_minutes").and_then(|v| v.as_i64()).unwrap_or(0);
                let sid = self.store.upsert_subscription(id, &name, &url, format, auto_min).await?;
                Ok(json!({ "id": sid }))
            }
            "subscriptions.sync" => {
                let id = str_param(&params, "id")?;
                let sub = self
                    .store
                    .subscription(&id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("未找到订阅记录: {id}"))?;
                let raw = sub.url.trim();
                let sync_result: anyhow::Result<(crate::net_gateway::GatewayParseResponse, Option<crate::net_gateway::SubscriptionUserInfo>)> = async {
                    let (parse_req, hdr_info) = if raw.starts_with("http://") || raw.starts_with("https://") {
                        let client = crate::client_net::build_http_client(std::time::Duration::from_secs(25)).await?;
                        let resp = client
                            .get(raw)
                            .header("User-Agent", "sing-box/1.14.5 mz-browser-pro")
                            .send()
                            .await?;
                        let status = resp.status();
                        let hdr_info = resp
                            .headers()
                            .get("subscription-userinfo")
                            .and_then(|v| v.to_str().ok())
                            .and_then(parse_subscription_userinfo);
                        if !status.is_success() {
                            anyhow::bail!("订阅服务器返回 HTTP {}", status.as_u16());
                        }
                        let body = resp.text().await?;
                        (
                            crate::net_gateway::GatewayParseRequest {
                                raw_content: Some(body),
                                url: None,
                                fetch_via_outbound: None,
                                user_agent: None,
                            },
                            hdr_info,
                        )
                    } else {
                        (
                            crate::net_gateway::GatewayParseRequest {
                                raw_content: Some(raw.to_string()),
                                url: None,
                                fetch_via_outbound: None,
                                user_agent: None,
                            },
                            None,
                        )
                    };
                    let parsed = self.net_gateway.parse_subscription(&parse_req).await?;
                    Ok((parsed, hdr_info))
                }.await;

                match sync_result {
                    Ok((parsed, hdr_info)) => {
                        let (added, updated, removed, orphaned) =
                            self.store.sync_subscription_nodes(&id, &parsed.nodes).await?;
                        let merged_info = hdr_info.or(parsed.user_info);
                        self.store
                            .record_subscription_sync_meta(&id, &parsed.format, merged_info.as_ref(), None)
                            .await?;
                        Ok(json!({
                            "format": parsed.format,
                            "total": parsed.nodes.len(),
                            "added": added,
                            "updated": updated,
                            "removed": removed,
                            "orphaned": orphaned,
                            "warnings": parsed.warnings,
                        }))
                    }
                    Err(e) => {
                        let _ = self
                            .store
                            .record_subscription_sync_meta(&id, &sub.format, None, Some(&e.to_string()))
                            .await;
                        Err(e)
                    }
                }
            }
            "subscriptions.delete" => {
                self.store.delete_subscription(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }
            "subscriptions.nodes" => {
                let sub_id = params.get("subscription_id").and_then(|v| v.as_str());
                Ok(serde_json::to_value(self.store.subscription_nodes(sub_id).await?)?)
            }
            "subscriptions.importUris" => {
                let raw_content = str_param(&params, "raw_content")?;
                let parsed = self
                    .net_gateway
                    .parse_subscription(&crate::net_gateway::GatewayParseRequest {
                        raw_content: Some(raw_content),
                        url: None,
                        fetch_via_outbound: None,
                        user_agent: None,
                    })
                    .await?;
                let ids = self.store.upsert_manual_nodes(&parsed.nodes).await?;
                Ok(json!({
                    "imported": ids.len(),
                    "ids": ids,
                    "format": parsed.format,
                    "warnings": parsed.warnings,
                }))
            }
            "subscriptions.probeNodes" => {
                let node_ids: Vec<String> = params
                    .get("node_ids")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect())
                    .unwrap_or_default();
                let all_nodes = self.store.subscription_nodes(None).await?;
                let targets: Vec<crate::net_gateway::ParsedGatewayNode> = all_nodes
                    .into_iter()
                    .filter(|n| node_ids.is_empty() || node_ids.contains(&n.id))
                    .filter_map(|n| {
                        serde_json::from_str::<serde_json::Value>(&n.outbound_json).ok().map(|outbound| {
                            crate::net_gateway::ParsedGatewayNode {
                                node_uid: n.node_uid,
                                subscription_id: n.subscription_id.unwrap_or_default(),
                                name: n.name,
                                protocol: n.protocol,
                                server: n.server,
                                port: n.port,
                                outbound,
                                status: n.status,
                                latency_ms: n.latency_ms,
                                exit_ip: n.exit_ip.unwrap_or_default(),
                                exit_country: String::new(),
                                exit_country_code: n.country_code.unwrap_or_default(),
                                exit_city: String::new(),
                                exit_timezone: n.timezone.unwrap_or_default(),
                                udp_supported: n.udp_supported,
                            }
                        })
                    })
                    .collect();
                if targets.is_empty() {
                    return Ok(json!({ "results": [] }));
                }
                let probe_url = crate::client_net::primary_probe_url(&crate::client_net::current());
                let resp = self
                    .net_gateway
                    .probe_nodes(&crate::net_gateway::GatewayProbeRequest {
                        nodes: &targets,
                        probe_url: Some(&probe_url),
                        timeout_ms: Some(10000),
                        concurrency: Some(fury_shared::api::SUBSCRIPTION_PROBE_CONCURRENCY),
                    })
                    .await?;
                self.store.update_node_probe_results(&resp.results).await?;
                Ok(serde_json::to_value(resp)?)
            }
            "subscriptions.deleteNode" => {
                self.store.delete_subscription_node(&str_param(&params, "id")?).await?;
                Ok(json!({}))
            }
            "subscriptions.updateNode" => {
                let id = str_param(&params, "id")?;
                let existing = self
                    .store
                    .subscription_node(&id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("未找到节点: {id}"))?;
                let raw_uri = params
                    .get("raw_uri")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let updated = if let Some(uri) = raw_uri {
                    let parsed = self
                        .net_gateway
                        .parse_subscription(&crate::net_gateway::GatewayParseRequest {
                            raw_content: Some(uri.to_string()),
                            url: None,
                            fetch_via_outbound: None,
                            user_agent: None,
                        })
                        .await?;
                    let first = parsed
                        .nodes
                        .into_iter()
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("未能从输入的节点 URI 中解析出有效代理配置"))?;
                    let final_name = params
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&first.name);
                    let outbound_json = serde_json::to_string(&first.outbound)?;
                    self.store
                        .update_subscription_node(
                            &id,
                            final_name,
                            &first.protocol,
                            &first.server,
                            first.port,
                            &outbound_json,
                        )
                        .await?
                } else {
                    let name = params
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&existing.name);
                    let server = params
                        .get("server")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&existing.server);
                    let port: u16 = match params.get("port").and_then(|v| v.as_u64()) {
                        Some(p) if (1..=65535).contains(&p) => p as u16,
                        Some(_) => anyhow::bail!("请输入有效端口 (1-65535)"),
                        None => existing.port,
                    };
                    let mut outbound_val: serde_json::Value = match params.get("outbound_json") {
                        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                            serde_json::from_str(s)
                                .map_err(|e| anyhow::anyhow!("出站 JSON 格式无效: {e}"))?
                        }
                        Some(v @ serde_json::Value::Object(_)) => v.clone(),
                        _ => serde_json::from_str(&existing.outbound_json)?,
                    };
                    let proto_override = params
                        .get("protocol")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    {
                        let obj = outbound_val
                            .as_object_mut()
                            .ok_or_else(|| anyhow::anyhow!("出站配置必须是 JSON 对象"))?;
                        obj.insert("server".to_string(), json!(server));
                        obj.insert("server_port".to_string(), json!(port));
                        if let Some(p) = proto_override {
                            obj.insert("type".to_string(), json!(p));
                        }
                    }
                    let final_proto = proto_override
                        .map(ToString::to_string)
                        .or_else(|| {
                            outbound_val
                                .get("type")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                        })
                        .unwrap_or_else(|| existing.protocol.clone());
                    let outbound_json = serde_json::to_string(&outbound_val)?;
                    self.store
                        .update_subscription_node(
                            &id,
                            name,
                            &final_proto,
                            server,
                            port,
                            &outbound_json,
                        )
                        .await?
                };
                Ok(serde_json::to_value(updated)?)
            }

            "profiles.gatewayBindingGet" => {
                let pid = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(self.store.get_gateway_binding(&pid).await?)?)
            }
            "profiles.gatewayBindingSet" => {
                let binding: crate::store::ProfileGatewayBindingRow = serde_json::from_value(params)?;
                if binding.strict_unique_ip {
                    if let Some(conflict) = self
                        .store
                        .find_unique_ip_conflict(
                            &binding.profile_id,
                            binding.expected_ip.as_deref(),
                            binding.primary_node_id.as_deref(),
                        )
                        .await?
                    {
                        anyhow::bail!("严格独享 IP 冲突：节点或预期出口 IP 已被环境「{conflict}」占用");
                    }
                }
                self.store.upsert_gateway_binding(&binding).await?;
                Ok(json!({ "saved": true }))
            }
            "profiles.gatewayBindingClear" => {
                let pid = str_param(&params, "profile_id")?;
                self.store.clear_gateway_binding(&pid).await?;
                if let Some(entry) = self.running.lock().await.get(&pid) {
                    if entry.via_gateway {
                        entry.relay.shutdown();
                    }
                }
                self.net_gateway.unbind_profile_if_running(&pid).await;
                Ok(json!({ "cleared": true }))
            }
            "profiles.gatewayHotSwitch" => {
                let pid = str_param(&params, "profile_id")?;
                let binding = self
                    .store
                    .get_gateway_binding(&pid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("该环境尚未配置 sing-box 网关绑定"))?;
                let req = self.build_gateway_bind_request(&binding).await?;
                let sw = crate::net_gateway::GatewaySwitchRequest {
                    mode: req.mode,
                    primary_outbound: req.primary_outbound,
                    landing_outbound: req.landing_outbound,
                    routing_policy: req.routing_policy,
                    bypass_domains: req.bypass_domains,
                    expected_ip: req.expected_ip,
                    expected_country: req.expected_country,
                    skip_initial_probe: false,
                };
                let res = self.net_gateway.switch_profile(&pid, &sw).await?;
                if let Some(entry) = self.running.lock().await.get(&pid) {
                    if entry.via_gateway {
                        entry.relay.revoke_active_sessions();
                    }
                }
                Ok(serde_json::to_value(res)?)
            }

            // -----------------------------------------------------------------
            // pre-launch anomaly lock guard
            // -----------------------------------------------------------------
            "profiles.launchGuardGet" => {
                let pid = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(crate::launch_guard::get_guard_status(&self.store, &pid).await?)?)
            }
            "profiles.launchGuardListLocked" => {
                Ok(serde_json::to_value(self.store.list_locked_launch_guards().await?)?)
            }
            "profiles.launchGuardUnlock" => {
                let pid = str_param(&params, "profile_id")?;
                Ok(serde_json::to_value(crate::launch_guard::unlock_guard(&self.store, &pid).await?)?)
            }
            "profiles.launchGuardLock" => {
                let pid = str_param(&params, "profile_id")?;
                let reason = params.get("reason").and_then(|v| v.as_str());
                Ok(serde_json::to_value(crate::launch_guard::lock_guard(&self.store, &pid, reason).await?)?)
            }

            // -----------------------------------------------------------------
            // multi-kernel management (Chromium + Camoufox)
            // -----------------------------------------------------------------
            "kernels.list" => {
                let counts = self.store.kernel_profile_counts().await.unwrap_or_default();
                let list = tokio::task::spawn_blocking(move || crate::kernels::list_with_status(&counts)).await?;
                Ok(serde_json::to_value(list)?)
            }
            "kernels.verify" => {
                let kid = str_param(&params, "kernel_id")?;
                let verification = tokio::task::spawn_blocking(move || crate::kernels::verify_kernel(&kid)).await??;
                Ok(serde_json::to_value(verification)?)
            }
            "kernels.download" => {
                let kid = str_param(&params, "kernel_id")?;
                let already = {
                    let map = self.kernel_downloads.lock().await;
                    map.get(&kid).is_some_and(|p| p.status == "downloading" || p.status == "extracting")
                };
                if already {
                    return Ok(json!({ "started": false, "already_running": true }));
                }
                let map = Arc::clone(&self.kernel_downloads);
                let kid_bg = kid.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::kernels::download_and_install(kid_bg.clone(), map).await {
                        tracing::error!(kernel = %kid_bg, error = %e, "kernel download failed");
                    }
                });
                Ok(json!({ "started": true }))
            }
            "kernels.downloadStatus" => {
                let map = self.kernel_downloads.lock().await;
                Ok(serde_json::to_value(&*map)?)
            }
            "kernels.importLocal" => {
                let kid = str_param(&params, "kernel_id")?;
                let path = str_param(&params, "path")?;
                let bin = tokio::task::spawn_blocking(move || {
                    crate::kernels::install_from_source(&kid, std::path::Path::new(&path))
                })
                .await??;
                Ok(json!({ "installed": true, "binary_path": bin.display().to_string() }))
            }
            "kernels.delete" => {
                let kid = str_param(&params, "kernel_id")?;
                let removed = crate::kernels::delete_kernel(&kid)?;
                Ok(json!({ "deleted": removed }))
            }

            // -----------------------------------------------------------------
            // client network settings & diagnostics
            // -----------------------------------------------------------------
            "settings.clientNetworkGet" => {
                Ok(serde_json::to_value(crate::client_net::current())?)
            }
            "settings.clientNetworkSet" => {
                let input: crate::client_net::ClientNetworkSettings =
                    serde_json::from_value(params)?;
                let _settings = crate::client_net::CLIENT_NETWORK_CHANGE.lock().await;
                if input.network_mode.trim().eq_ignore_ascii_case("builtin") {
                    let id = input.builtin_node_id.as_deref().unwrap_or_default().trim();
                    if id.is_empty() || !self.store.subscription_node(id).await?.is_some_and(|node| !node.is_orphaned) {
                        anyhow::bail!("请选择一个有效的内置代理节点");
                    }
                }
                let previous = crate::client_net::current();
                let saved = crate::client_net::save(&input)?;
                if previous.network_mode == "builtin"
                    && (saved.network_mode != "builtin" || saved.builtin_node_id != previous.builtin_node_id)
                {
                    self.net_gateway.clear_client_proxy().await;
                }
                Ok(serde_json::to_value(saved)?)
            }
            "settings.clientNetworkProxy" => {
                let settings = crate::client_net::current();
                let url = crate::client_net::builtin_proxy_url(&settings).await?;
                Ok(json!({ "url": url.as_str(), "compat_mode": settings.compat_mode }))
            }
            "settings.checkLocalNetwork" => {
                let draft = if params.get("network_mode").is_some() {
                    Some(serde_json::from_value::<crate::client_net::ClientNetworkSettings>(params)?)
                } else {
                    None
                };
                Ok(serde_json::to_value(crate::client_net::check_local_network(draft).await)?)
            }
            "settings.checkSystemProxy" => {
                Ok(serde_json::to_value(crate::client_net::check_system_proxy().await)?)
            }
            "settings.checkProxyNetwork" => {
                let draft = if params.get("network_mode").is_some() {
                    Some(serde_json::from_value::<crate::client_net::ClientNetworkSettings>(params)?)
                } else {
                    None
                };
                Ok(serde_json::to_value(crate::client_net::check_proxy_network(draft).await)?)
            }
            "settings.systemIsolationStatus" => {
                Ok(self.system_isolation_status())
            }

            other => anyhow::bail!("unknown method {other:?}"),
        }
    }

    /// Ask a proxy where its traffic comes out.
    ///
    /// The same request the operator's "where does it come out?" button makes,
    /// so a launch and a check can never disagree about an exit.
    ///
    /// `url` is absent for a profile opening with no proxy. The question is the
    /// same one and the answer is this machine — asked directly, because there
    /// is nothing in between.
    async fn resolve_exit(
        upstream: Option<crate::relay::Upstream>,
        checker_url: Option<&str>,
    ) -> anyhow::Result<ExitFacts> {
        let checker = crate::geoip::checker(checker_url);

        // Through the relay, as the profile's own traffic and the check go:
        // see `relay::via`. Held in `via` until the body is read.
        let timeout = std::time::Duration::from_secs(15);
        let via = match upstream {
            Some(u) => Some(crate::relay::via(u, timeout).await?),
            None => None,
        };
        let direct;
        let client = match &via {
            Some(v) => v.client(),
            // Explicit rather than merely absent: reqwest reads the system
            // proxy environment by default, and a profile told to go out
            // without a proxy must not pick one up from a shell variable.
            None => {
                direct = reqwest::Client::builder().timeout(timeout).no_proxy().build()?;
                &direct
            }
        };

        let res = client.get(&checker.endpoint).send().await?;
        let status = res.status().as_u16();
        let text = res.text().await?;
        // An answer with no IP is an error here, not empty facts: the caller
        // keeps the exit it remembered rather than recording blanks over it
        // (issue 39).
        let (body, _) = crate::geoip::exit_ip(status, &text)?;
        // `loc` is "lat,lng" and was being thrown away. It comes from the same
        // request as the timezone and describes the same place, which is exactly
        // the property geolocation needs: a profile whose clock follows Berlin
        // while its position follows the host machine is the contradiction the
        // timezone work existed to remove, one field over.
        //
        // Same overlay as `proxies.check` so a launch and a check can never
        // disagree about an exit. A database that will not open, or has no
        // record for this exit, does not throw away the checker's answer,
        // which is already in hand: the launch carries on with that and the
        // log says why the file was not used. (The check button, by contrast,
        // reports a failing file the operator named, because that is where
        // they are looking at the path.)
        let exit = crate::geoip::overlay(&body, &checker);
        if let Some(e) = &exit.db_error {
            tracing::warn!(error = %e, "the GeoIP database was not used for this launch");
        }
        Ok(ExitFacts {
            ip: exit.ip,
            country: exit.country,
            timezone: exit.timezone,
            location: exit.location,
        })
    }

    async fn build_gateway_bind_request(
        &self,
        binding: &crate::store::ProfileGatewayBindingRow,
    ) -> anyhow::Result<crate::net_gateway::GatewayBindRequest> {
        let primary_id = binding
            .primary_node_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("网关绑定缺少主节点 ID"))?;
        let primary_node = self
            .store
            .subscription_node(primary_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("未找到主节点（可能已被清理）: {primary_id}"))?;
        let primary_outbound: serde_json::Value = serde_json::from_str(&primary_node.outbound_json)
            .map_err(|e| anyhow::anyhow!("主节点配置损坏: {e}"))?;

        let landing_outbound = if binding.mode == "chain" {
            if let Some(lid) = binding.landing_node_id.as_deref().filter(|s| !s.is_empty()) {
                let landing_node = self
                    .store
                    .subscription_node(lid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("未找到链式落地节点: {lid}"))?;
                Some(serde_json::from_str(&landing_node.outbound_json)?)
            } else if let Some(pid) = binding.landing_proxy_id.as_deref().filter(|s| !s.is_empty()) {
                let px = self
                    .store
                    .proxy_with_secrets(pid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("未找到链式静态落地代理: {pid}"))?;
                Some(crate::net_gateway::fury_proxy_to_singbox_outbound(&px)?)
            } else {
                anyhow::bail!("链式代理模式必须选择一个落地节点或静态住宅代理");
            }
        } else {
            None
        };

        Ok(crate::net_gateway::GatewayBindRequest {
            profile_id: binding.profile_id.clone(),
            mode: binding.mode.clone(),
            primary_outbound,
            landing_outbound,
            routing_policy: "strict_global".to_string(),
            bypass_domains: Vec::new(),
            block_on_ip_change: binding.check_ip_change,
            block_on_country_change: binding.check_country_change,
            expected_ip: binding.expected_ip.clone(),
            expected_country: binding.expected_country.clone(),
            probe_url: Some(crate::client_net::primary_probe_url(&crate::client_net::current())),
            drift_interval_sec: Some(45),
            skip_initial_probe: false,
        })
    }

    async fn launch(
        &self,
        profile_id: &str,
        server: Option<crate::sync::Server>,
        lock_token: Option<String>,
        inline: Option<Profile>,
        team: Option<TeamKeys>,
        restrictions: Option<fury_shared::rbac::LaunchRestrictions>,
        cdp: bool,
        background: bool,
        force: bool,
    ) -> anyhow::Result<serde_json::Value> {
        let is_team_launch = server.is_some() || team.is_some() || lock_token.is_some();
        let restrictions = if is_team_launch {
            if server.is_none() || lock_token.is_none() || inline.is_none() {
                return Err(Coded {
                    code: "err.teamLockRequired",
                    message: "团队环境启动缺少服务端连接或有效锁令牌，已拒绝启动。".into(),
                }
                .into());
            }
            restrictions.ok_or_else(|| Coded {
                code: "err.restrictionsMissing",
                message: "团队环境启动缺少服务端授权策略（restrictions），已拒绝启动。".into(),
            })?
        } else {
            restrictions.unwrap_or_else(|| {
                fury_shared::rbac::LaunchRestrictions::for_perms(
                    fury_shared::rbac::PermSet::full_profile_work(),
                )
            })
        };
        if cdp && restrictions.deny_cdp {
            return Err(Coded {
                code: "err.cdpDenied",
                message: "当前团队授权禁止启用调试接口（CDP），已拒绝本次启动。".into(),
            }
            .into());
        }
        let wants_cdp = cdp && !restrictions.deny_cdp;

        let profile_key = team.as_ref().map(|t| t.profile_key);
        let key_generation = team.as_ref().and_then(|t| t.key_generation);
        // The lock is renewed from here, before the exit check and the bundle
        // pull, either of which can take longer than the lock lives. Aborted by
        // the guard if the launch fails, so a lock is never kept alive for a
        // browser that did not start. See sync::keep_alive.
        struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                if let Some(h) = self.0.take() {
                    h.abort();
                }
            }
        }
        let mut heartbeat_guard = AbortOnDrop(match (server.as_ref(), lock_token.as_ref()) {
            (Some(srv), Some(token)) => Some(crate::sync::keep_alive(
                srv.clone(),
                profile_id.to_string(),
                token.clone(),
            )),
            _ => None,
        });
        // Held to the end of this function: by then the browser is in
        // `running`, or the launch failed and the profile is free again.
        let (closed_unseen, _opening) = {
            let mut running = self.running.lock().await;
            let closed_unseen = match running.get_mut(profile_id) {
                // try_wait rather than a stored flag: the browser may have been
                // closed from its own window, and reporting it as open would
                // leave the operator with a profile they cannot start.
                Some(existing) => {
                    if existing.child.try_wait()?.is_none() {
                        anyhow::bail!("this profile is already open");
                    }
                    true
                }
                None => false,
            };
            // The same sentence: to whoever clicked twice, it is open.
            let opening = Opening::take(&self.opening, profile_id)
                .ok_or_else(|| anyhow::anyhow!("this profile is already open"))?;
            (closed_unseen, opening)
        };
        // Closed from its own window and not yet reaped. The whole teardown,
        // not just the relay: this used to abort the relay and drop the entry,
        // so a team profile reopened within two seconds of closing never
        // pushed the session it had just finished.
        if closed_unseen {
            if let Err(e) = self.stop(profile_id).await {
                tracing::warn!(profile = %profile_id, error = format!("{e:#}"), "could not tidy up after it");
            }
        }

        // A team profile does not exist in this machine's store — it lives on
        // the server, and the shell has already fetched it, opened the proxy
        // credentials with the organisation key, and handed the result down.
        //
        // The shell does that unsealing, not the agent, and deliberately: the
        // organisation key opens every proxy and every profile in the team, and
        // this is the process that runs a browser executing other people's
        // JavaScript all day. It gets the one profile it was asked for.
        let from_server = inline.is_some();
        let profile = match inline {
            Some(p) => p,
            None => self
                .store
                .profile(profile_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("no such profile"))?,
        };

        // A profile with no proxy is refused, unless its owner has said in as
        // many words that this one may open without.
        //
        // The refusal is the default and stays the default — everything the
        // core does goes through the proxy, and without one it goes out through
        // this machine — but it was absolute, and that made the application
        // useless for the ordinary cases that have no account to protect:
        // reading documentation, testing a fingerprint, filling the profile in
        // before its proxy has been bought.
        //
        // `from_server` is checked as well as the flag. A team profile's row
        // lives on the server, which refuses to hand out a launch spec with no
        // proxy at all, and a flag arriving inline could otherwise be set by
        // anything that could reach this socket.
        let gw_binding = if !from_server {
            self.store.get_gateway_binding(&profile.id).await?
        } else {
            None
        };
        let uses_gateway = gw_binding
            .as_ref()
            .is_some_and(|b| b.mode != "legacy" && b.primary_node_id.is_some());

        let proxy = profile.proxy.as_ref();
        if gw_binding
            .as_ref()
            .is_some_and(|b| b.mode != "legacy" && b.primary_node_id.is_none())
        {
            return Err(Coded {
                code: "err.noProxy",
                message: "此环境已启用网关代理模式但主节点缺失，已按 Fail-Closed 策略拒绝启动（不会降级走本地直连或软件代理）".into(),
            }
            .into());
        }
        if !uses_gateway && profile.proxy_id.is_some() && proxy.is_none() {
            return Err(Coded {
                code: "err.noProxy",
                message: "此环境绑定的代理已不存在或不可用，已按 Fail-Closed 策略拒绝启动（不会降级走本地直连或软件代理）".into(),
            }
            .into());
        }
        if proxy.is_none() && !uses_gateway && (from_server || !profile.allow_no_proxy) {
            return Err(Coded {
                // Two codes for one sentence, because what to do next differs:
                // a profile of this machine's can be given the permission in
                // its own settings, and a team one cannot be given it at all.
                code: if from_server { "err.noProxyTeam" } else { "err.noProxy" },
                message: "this profile has no proxy. Everything the core does goes through one, \
                          so launching without it would send traffic from this machine's own \
                          address"
                    .into(),
            }
            .into());
        }

        let resolved_kernel = crate::kernels::resolve_for_launch(profile.kernel_id.as_deref())?;
        let core = resolved_kernel.binary_path.clone();

        // The persona as this profile presents it, with anything the operator
        // pinned by hand applied and the whole re-validated: an override that
        // makes an impossible machine is refused here exactly like a bad
        // catalogue entry, not launched.
        let persona = crate::personas::load(&profile.persona_id)?;
        let mut persona = profile
            .overrides
            .apply(&persona, &crate::personas::all())
            .map_err(|errs| {
                anyhow::anyhow!(
                    "the machine settings of this profile describe a machine that does not exist:\n  {}",
                    errs.join("\n  ")
                )
            })?;
        crate::personas::fit_to_host(&mut persona, profile.overrides.cores.is_some());
        if let Err(errs) = persona.validate() {
            anyhow::bail!(
                "persona {} is inconsistent and would stand out:\n  {}",
                persona.id,
                errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n  ")
            );
        }

        let mut gw_unbind_guard = UnbindGatewayOnDrop {
            gw: None,
            profile_id: profile.id.clone(),
        };

        let mut via_gateway = false;
        let mut using_client_proxy = false;
        let mut gw_exit: Option<crate::net_gateway::GatewayExitProfile> = None;
        let proxy_fingerprint: Option<String>;

        let upstream = if let (true, Some(binding)) = (uses_gateway, &gw_binding) {
            if binding.strict_unique_ip {
                if let Some(conflict) = self
                    .store
                    .find_unique_ip_conflict(
                        &profile.id,
                        binding.expected_ip.as_deref(),
                        binding.primary_node_id.as_deref(),
                    )
                    .await?
                {
                    anyhow::bail!("严格独享 IP 冲突：代理节点或出口 IP 已被环境「{conflict}」占用");
                }
            }
            let mut bind_req = self.build_gateway_bind_request(binding).await?;
            if force {
                bind_req.expected_ip = None;
                bind_req.expected_country = None;
            }
            let bound = self.net_gateway.bind_profile(&profile.id, &bind_req).await?;
            gw_unbind_guard.gw = Some(Arc::clone(&self.net_gateway));
            via_gateway = true;
            gw_exit = bound.exit_profile.clone();
            proxy_fingerprint = Some(format!(
                "gateway:{}:{:?}:{:?}",
                binding.mode,
                binding.primary_node_id,
                binding
                    .landing_node_id
                    .as_ref()
                    .or(binding.landing_proxy_id.as_ref())
            ));
            bound.window_upstream()?
        } else {
            match proxy {
                Some(p) => {
                    proxy_fingerprint = Some(format!("{}://{}:{}", p.kind, p.host, p.port));
                    crate::parse_upstream(&p.url())?
                        .for_os(crate::syn_shape::Os::from_persona(&persona.os.name))
                }
                None => {
                    let resolved = crate::client_net::resolve_window_upstream(
                        &crate::client_net::current(),
                        &self.store,
                        &self.net_gateway,
                    )
                    .await?;
                    using_client_proxy = !matches!(resolved.upstream, crate::relay::Upstream::Direct);
                    proxy_fingerprint = Some(resolved.fingerprint.clone());
                    if using_client_proxy {
                        tracing::info!(
                            profile = %profile.name,
                            mode = %resolved.mode,
                            proxy = ?resolved.proxy_display,
                            "opening without profile proxy: routing through software client network"
                        );
                    } else {
                        tracing::warn!(
                            profile = %profile.name,
                            mode = %resolved.mode,
                            "opening without profile proxy and software network resolves to direct: \
                             every site this window visits sees this machine's own address"
                        );
                    }
                    resolved
                        .upstream
                        .for_os(crate::syn_shape::Os::from_persona(&persona.os.name))
                }
            }
        };
        // The profile's lists, unioned. Read at launch rather than held in
        // memory: a list edited between launches should take effect on the
        // next one without anything having to notice it changed.
        let blocked = {
            let mut all = load_blocklists(&profile.blocklists);
            // This machine's `@local` lists, whichever profile this is,
            // personal or team: what is reachable on the local network is a
            // fact about the machine, not about a profile. Only ever local
            // entries, so nothing here can loosen what follows.
            all.merge(load_local_lists());
            // The organisation's lists, by grant. Same parser, same merge rule
            // — a whitelist among them narrows, a blocklist subtracts — and
            // nothing the operator's own machine holds can loosen them.
            for l in &profile.inline_lists {
                all.merge(crate::blocklist::Blocklist::parse(&l.body));
            }
            std::sync::Arc::new(all)
        };
        // Kept for the exit lookup below, which has to leave the same way —
        // through WireGuard, the very same tunnel (`wg_stack::Shared`), or
        // the software's own proxy when `allow_no_proxy` follows it.
        let has_effective_proxy = via_gateway || proxy.is_some() || using_client_proxy;
        let exit_upstream = has_effective_proxy.then(|| upstream.clone());

        // A profile that pins neither its timezone nor its languages follows its
        // exit for both, and both come out of one lookup.
        //
        // Claiming UTC while leaving through Berlin is the cheapest thing a
        // detector checks: one subtraction between
        // Intl.DateTimeFormat().resolvedOptions().timeZone and the geolocation
        // of the address the request came from. Announcing `en-US,en` from that
        // same Berlin exit is the same check one field over — Accept-Language
        // against the exit country — and it used to be hardcoded here.
        //
        // Asked for once. The stored answer is used when there is one; a second
        // in front of a launch is worth less than an account, but two seconds
        // for two questions with one answer is waste.
        let want_timezone = profile.timezone.is_none();
        let want_languages = profile.languages.is_none();
        let mut exit_country = gw_exit
            .as_ref()
            .and_then(|e| (!e.country_code.trim().is_empty()).then(|| e.country_code.clone()))
            .or_else(|| proxy.and_then(|p| p.last_country.clone()));
        let mut exit_timezone = gw_exit
            .as_ref()
            .and_then(|e| (!e.timezone.trim().is_empty()).then(|| e.timezone.clone()))
            .or_else(|| proxy.and_then(|p| p.last_timezone.clone()));
        let mut exit_location = gw_exit
            .as_ref()
            .and_then(|e| match (e.lat, e.lon) {
                (Some(la), Some(lo)) => Some(format!("{la},{lo}")),
                _ => None,
            })
            .or_else(|| proxy.and_then(|p| p.last_location.clone()));
        let mut exit_ip: Option<String> = gw_exit
            .as_ref()
            .and_then(|e| (!e.ip.trim().is_empty()).then(|| e.ip.clone()));

        if (has_effective_proxy && exit_ip.is_none())
            || (want_timezone && exit_timezone.is_none())
            || (want_languages && exit_country.is_none())
            || exit_location.is_none()
        {
            // With no proxy the question is still worth asking, and the answer
            // is this machine. A profile that follows its exit and then claims
            // UTC from a Warsaw address is the contradiction all of this exists
            // to avoid, and it does not stop being one because the address is
            // the operator's own. The request goes out directly — which is
            // where every request from this profile is about to go anyway.
            let exit_started = std::time::Instant::now();
            let resolved = Self::resolve_exit(
                exit_upstream.clone(),
                proxy.and_then(|p| p.checker_url.as_deref()),
            )
            .await;
            let exit_ms = exit_started.elapsed().as_millis() as u64;
            match resolved {
                Ok(facts) => {
                    // Remembered against the proxy row, when there is one.
                    // Nothing to remember it against otherwise, and this
                    // machine's address is not a thing to cache: it changes
                    // with the network the laptop is on.
                    if let Some(px) = proxy {
                        let _ = self
                            .store
                            .record_exit(
                                &px.id,
                                facts.ip.as_deref(),
                                facts.country.as_deref(),
                                facts.timezone.as_deref(),
                                facts.location.as_deref(),
                            )
                            .await;
                    }
                    // Only overwrite with an answer. A checker that returns a
                    // timezone and no country must not blank a country we
                    // already had.
                    exit_ip = facts.ip.clone();
                    exit_country = facts.country.or(exit_country);
                    exit_timezone = facts.timezone.or(exit_timezone);
                    exit_location = facts.location.or(exit_location);
                }
                Err(e) => {
                    if has_effective_proxy && !via_gateway && !force {
                        if using_client_proxy {
                            anyhow::bail!(
                                "软件网络代理出口检测失败，已按 Fail-Closed 策略拒绝启动（不会回退本机直连，也防止以错误的 UTC/语言污染环境）：{e:#}"
                            );
                        }
                        anyhow::bail!(
                            "代理出口检测失败，已按 Fail-Closed 策略拒绝启动（不会回退本机直连/软件代理，也防止以错误的 UTC/语言污染环境）：{e:#}"
                        );
                    }
                    tracing::warn!(error = format!("{e:#}"), exit_ms, "could not resolve the proxy exit");
                }
            }
        }

        let timezone = profile.timezone.clone().unwrap_or_else(|| {
            // UTC only when the exit could not be reached at all. It is a guess,
            // and the log says so rather than letting a launch look like it
            // followed something.
            exit_timezone.clone().unwrap_or_else(|| {
                tracing::warn!(
                    profile = %profile.name,
                    "launching with UTC: this profile follows its exit and the exit did not answer"
                );
                "UTC".into()
            })
        });

        // What a Chrome installed in that country would say. Not our opinion of
        // it: `fury_shared::locale` is generated from Chromium's own shipped
        // locales and its own IDS_ACCEPT_LANGUAGES values, so a German exit
        // gets `de-DE,de,en-US,en` because that is the string Chrome ships for
        // a German install — including the English tail, which is why this does
        // not make the profile look like a monolingual German.
        let exit_locale = exit_country
            .as_deref()
            .and_then(fury_shared::locale::for_country);
        if want_languages && exit_locale.is_none() {
            tracing::warn!(
                profile = %profile.name,
                country = ?exit_country,
                "launching with en-US: this profile follows its exit and the exit country \
                 is unknown or has no locale row"
            );
        }
        let locale = exit_locale.unwrap_or(fury_shared::locale::FALLBACK);

        let languages = profile.languages.clone().unwrap_or_else(|| {
            locale.languages.iter().map(|s| (*s).to_string()).collect()
        });

        // The UI locale for --lang, which is how a real Chrome ends up with a
        // matching ICU default. A profile that pins its own languages picks the
        // UI locale from the first of them, so the two never disagree; see
        // `ui_locale_for`.
        let ui_locale = match &profile.languages {
            Some(langs) => fury_shared::locale::ui_locale_for(langs.first().map(|s| s.as_str())),
            None => locale.ui.to_string(),
        };

        let full_ver = if resolved_kernel.major_version == crate::CHROME_MAJOR {
            crate::CHROME_FULL_VERSION.to_string()
        } else {
            format!("{}.0.0.0", resolved_kernel.major_version)
        };
        let mut ctx = fury_shared::persona::ProfileContext {
            timezone,
            languages,
            ui_locale,
            // Same lookup as the timezone, so the two cannot disagree.
            geolocation: exit_location.as_deref().and_then(parse_location),
            chrome_major: resolved_kernel.major_version,
            chrome_full_version: full_ver,
        };
        // A pinned UI locale or position wins over the exit. The UI locale is
        // read back out of the context for `--lang` below, so the command line
        // and the config cannot disagree about it.
        profile.overrides.apply_context(&mut ctx);
        let ui_locale = ctx.ui_locale.clone();
        let mut config = persona.derive_core_config(profile.fp_seed as u64, &ctx);
        profile.overrides.apply_config(&mut config);
        if has_effective_proxy {
            config["webrtc"]["ipHandlingPolicy"] = serde_json::json!("disable_non_proxied_udp");
        }
        if profile.overrides.webrtc != Some(fury_shared::overrides::WebRtcPolicy::Disabled) {
            let effective_webrtc_ip = profile
                .overrides
                .webrtc_public_ip
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(exit_ip.as_deref());
            add_webrtc_exit(&mut config, effective_webrtc_ip);
        }
        // The window's name on the Windows taskbar (patch 0904). Not part of
        // the persona: it is what the operator calls the profile, and nothing
        // a page can read -- the window title is the browser's own.
        if let Some(name) = crate::dock::display_name(&profile.name) {
            config["window"] = serde_json::json!({ "profileName": name });
        }

        let dir = paths::profile_dir(&profile.id);
        std::fs::create_dir_all(&dir)?;
        // Left behind by the previous run, and indistinguishable from this
        // one's once the browser is up.
        let _ = std::fs::remove_file(dir.join("DevToolsActivePort"));

        // Pull before launching, not after. A browser started on stale data and
        // then overwritten mid-session is worse than one that waited: the pages
        // it already loaded belong to the old cookie jar.
        let sealer = match profile_key {
            Some(key) => crate::bundle::Sealer::Shared {
                key,
                vault: Some(self.store.vault()),
            },
            None => crate::bundle::Sealer::Machine(self.store.vault()),
        };

        // The key the browser will encrypt this profile's cookies with, and the
        // guard that stops a wrong one destroying them.
        //
        // Only for a profile that has a key of its own — a team profile. A local
        // one keeps using the machine's keychain, which is what it does today
        // and which is correct for something that never leaves.
        //
        // The guard matters more than the key. Chromium does not skip a cookie
        // row it cannot decrypt: it deletes every row in that eTLD+1 group, and
        // `stop` then packs the emptied jar and pushes it. So a mismatch has to
        // be caught HERE, before the browser sees the directory, because after
        // that the damage is done and saved. Refusing to launch is the only
        // answer that leaves the data intact.
        let os_crypt_key = team.as_ref().map(|t| {
            t.cookie_key
                .unwrap_or_else(|| fury_shared::keys::os_crypt_key(&t.profile_key, &profile.id))
        });
        let key_marker = dir.join("Fury Key Id");
        if let Some(key) = os_crypt_key.as_ref() {
            let want = fury_shared::keys::key_fingerprint(key);
            if let Ok(found) = std::fs::read_to_string(&key_marker) {
                let found = found.trim();
                if !found.is_empty() && found != want {
                    // Coded, because this one lands in the Open banner: it
                    // reached a Russian window as the English sentence below.
                    return Err(Coded {
                        code: "err.cookieKeyChanged",
                        // Since 0.3.20 a rotation carries the cookie key over
                        // (migration 0020) and a retired organisation key is
                        // caught by the shell before it gets here, so what is
                        // left is a profile last opened before a rotation made
                        // by an older Fury, which did not.
                        message: "this profile's cookies were saved under a key that no longer \
                                  exists: the organisation key was replaced by a version of Fury \
                                  that did not carry the cookie key over. Opening the profile \
                                  would make the browser delete those cookies, so it was not opened"
                            .into(),
                    }
                    .into());
                }
            }
        }

        let mut pulled_version = 0;
        if let Some(srv) = server.as_ref() {
            // Timed, both halves. A tester's launch took two minutes between the
            // exit check and "pulled bundle" while his server said it answered
            // in 0.1 s, and the log could not say whether the time went on the
            // wire or on writing the profile to disk. Now it says.
            let fetch_started = std::time::Instant::now();
            let held = crate::unsynced::held(&profile.id);
            let fetched = srv.fetch_bundle(&profile.id, held).await?;
            let fetch_ms = fetch_started.elapsed().as_millis() as u64;
            use crate::sync::Fetched;
            match fetched {
                // The copy here is the server's current one, so there is
                // nothing to download and nothing to unpack. A server older
                // than the If-None-Match answer sends the bundle anyway, and
                // the version says the same thing; that saves the unpack.
                Fetched::Unchanged(version) => {
                    tracing::info!(profile = %profile.name, version, fetch_ms, "this machine already holds the server's version");
                    pulled_version = version;
                }
                Fetched::Bundle { version, bytes, .. } if held == Some(version) => {
                    tracing::info!(
                        profile = %profile.name,
                        version,
                        bytes = bytes.len(),
                        fetch_ms,
                        "this machine already holds the server's version; downloaded anyway, because this server does not answer If-None-Match yet"
                    );
                    pulled_version = version;
                }
                Fetched::Bundle { bytes, wrapped, version } => {
                    let size = bytes.len();
                    // Not over a session this machine never managed to upload.
                    // See unsynced.rs.
                    use crate::unsynced::Pull;
                    match crate::unsynced::decide(crate::unsynced::base(&profile.id), version) {
                        Pull::KeepLocal => tracing::warn!(
                            profile = %profile.name,
                            version,
                            "keeping this machine's copy: its last session never reached the \
                             server and nobody has uploaded since; it goes up when this one closes"
                        ),
                        pull => {
                            if pull == Pull::SetAsideThenUnpack {
                                let aside = crate::unsynced::set_aside(&profile.id)?;
                                tracing::warn!(
                                    profile = %profile.name,
                                    version,
                                    kept = %aside.display(),
                                    "this machine's last session never reached the server, and \
                                     someone uploaded since; theirs is used, ours is kept aside"
                                );
                            }
                            let unpack_started = std::time::Instant::now();
                            let files = crate::bundle::unpack(&bytes, &wrapped, &sealer, &dir)?;
                            crate::unsynced::record_held(&profile.id, version);
                            tracing::info!(
                                profile = %profile.name,
                                version,
                                bytes = size,
                                files,
                                fetch_ms,
                                unpack_ms = unpack_started.elapsed().as_millis() as u64,
                                "pulled bundle"
                            );
                        }
                    }
                    pulled_version = version;
                }
                // A profile shared before it was ever opened has a row and no
                // bytes. Starting empty is correct; refusing would make the
                // first launch of every shared profile fail.
                Fetched::Nothing => tracing::info!(profile = %profile.name, fetch_ms, "no bundle on the server yet"),
            }
            // Bundles packed before 0.2.11 carry the packer's DevToolsActivePort
            // (bundle.rs, SKIP), and unpacking one put it back after the removal
            // above. Removed again for those.
            let _ = std::fs::remove_file(dir.join("DevToolsActivePort"));
        }

        // The bookmark sets this profile has, onto its bookmarks bar. Never a
        // reason not to open the browser: a profile without its working links
        // is still a profile somebody needs open.
        match crate::bookmarks::apply(&dir, &crate::bookmarks::Book::load(paths::bookmarks_file()).sets, &profile.id) {
            Ok(true) => tracing::info!(profile = %profile.name, "wrote the profile's bookmark sets"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, profile = %profile.name, "could not write the profile's bookmark sets"),
        }

        // Last time it was killed rather than closed (or the machine went
        // down): without this Chromium would not restore the tabs.
        if crate::launcher::forget_unclean_exit(&dir) {
            tracing::info!(profile = %profile.name, "last session ended uncleanly; its tabs will be restored");
        }

        // The profile's own pages on every launch, the start page on the first.
        let mut configured_urls = Vec::new();
        for raw in &profile.start_urls {
            if raw.trim().is_empty() {
                continue;
            }
            configured_urls.push(crate::launcher::validate_http_start_url(raw)?);
        }
        // The team's current bundle has been unpacked before reading the
        // profile's landing page address.
        let relay = crate::relay::Relay::new(upstream)
            .with_auth(crate::relay::RelayAuth::profile_only())
            .blocking(blocked)
            .with_profile_start_page(&dir)
            .await;
        let start_urls = start_urls_for(&dir, &configured_urls, &relay.start_url());
        let probe_path = relay.probe_path();
        let (relay_port, relay_task) = relay.serve(0).await?;
        // Loopback makes the diagnostic page a secure context for the browser
        // APIs it tests. Its token belongs to this relay run.
        let probe_url = format!("http://127.0.0.1:{relay_port}{probe_path}");

        // Whatever has been installed for this profile. Read from disk rather
        // than from the database: the directory is what the browser will
        // actually be handed, and a row saying otherwise after a bundle arrived
        // from a colleague's machine would be a row that is wrong.
        let extensions: Vec<std::path::PathBuf> =
            crate::ext::installed(&paths::extensions_dir(&profile.id))
                .into_iter()
                .map(|e| std::path::PathBuf::from(e.path))
                .collect();

        let baseline_snapshot = {
            let mut summary = std::collections::BTreeMap::new();
            summary.insert("persona_id".into(), persona.id.clone());
            summary.insert("os".into(), format!("{} {}", persona.os.name, persona.os.display_version()));
            summary.insert("gpu".into(), persona.gpu.webgl_renderer.clone());
            summary.insert("screen".into(), format!("{}x{}@{}", persona.screen.width, persona.screen.height, persona.screen.device_pixel_ratio));
            summary.insert("cpu_cores".into(), persona.cpu.cores.to_string());
            summary.insert("memory_gb".into(), persona.memory_gb.to_string());
            summary.insert("timezone".into(), ctx.timezone.clone());
            summary.insert("languages".into(), ctx.languages.join(","));
            summary.insert("fp_seed".into(), profile.fp_seed.to_string());
            let hash = crate::launch_guard::compute_fingerprint_summary_hash(&summary);
            crate::launch_guard::LaunchBaselineSnapshot {
                exit_ip: exit_ip.clone(),
                exit_country: exit_country.clone(),
                exit_timezone: exit_timezone.clone(),
                kernel_id: Some(resolved_kernel.id.clone()),
                proxy_fingerprint: proxy_fingerprint.clone(),
                fingerprint_hash: hash,
                fingerprint_summary: summary,
            }
        };

        if !from_server && !force {
            let launch_ov = profile.overrides.launch.as_ref();
            let check_ip = launch_ov
                .and_then(|l| l.stop_on_ip_change)
                .unwrap_or_else(|| gw_binding.as_ref().map_or(true, |b| b.check_ip_change));
            let check_country = launch_ov
                .and_then(|l| l.stop_on_country_change)
                .unwrap_or_else(|| gw_binding.as_ref().map_or(true, |b| b.check_country_change));
            let check = crate::launch_guard::evaluate_and_lock_if_anomalous(
                &self.store,
                &profile.id,
                &baseline_snapshot,
                check_ip,
                check_country,
            )
            .await?;
            if !check.allowed {
                return Err(Coded {
                    code: "err.envLocked",
                    message: serde_json::to_string(&check)?,
                }
                .into());
            }
        }

        let runtime_tmp = paths::prepare_runtime_tmp_dir(&profile.id)
            .context("创建浏览器运行临时目录失败")?;

        let strict_wfp = crate::client_net::current().strict_system_isolation
            || profile.overrides.launch.as_ref().and_then(|prefs| prefs.strict_system_isolation) == Some(true);
        let app_paths = browser_app_paths(resolved_kernel.engine, &core);
        let wfp_enforced = match self.wfp.register_profile(&profile.id, &app_paths, relay_port, strict_wfp) {
            Ok(enforced) => enforced,
            Err(e) => {
                return Err(Coded {
                    code: "err.wfpRequired",
                    message: format!(
                        "已启用系统级严格隔离（Windows WFP），但出站约束初始化失败，已按 Fail-Closed 拒绝启动浏览器：{e}"
                    ),
                }
                .into());
            }
        };
        struct WfpCleanupGuard {
            wfp: Arc<fury_platform::WfpPolicyManager>,
            profile_id: String,
            armed: bool,
        }
        impl Drop for WfpCleanupGuard {
            fn drop(&mut self) {
                if self.armed {
                    self.wfp.unregister_profile(&self.profile_id);
                }
            }
        }
        let mut wfp_guard = WfpCleanupGuard {
            wfp: Arc::clone(&self.wfp),
            profile_id: profile.id.clone(),
            armed: true,
        };

        let mut child = match resolved_kernel.engine {
            crate::kernels::KernelEngine::Chromium => {
                if let Some(prefs) = profile.overrides.launch.as_ref() {
                    launcher::prepare_launch_prefs(&dir, prefs);
                }
                launcher::spawn(&launcher::LaunchSpec {
                    dock_name: Some((&profile.id, &profile.name)),
                    core_binary: &core,
                    user_data_dir: &dir,
                    config: &config,
                    relay_port,
                    protect_proxy_route: has_effective_proxy,
                    extensions: &extensions,
                    restrictions: restrictions.clone(),
                    start_urls: &start_urls,
                    os_crypt_key,
                    ui_locale: &ui_locale,
                    debug_port: wants_cdp.then_some(0),
                    background,
                    headless: false,
                    launch_prefs: profile.overrides.launch.as_ref(),
                    runtime_tmp_dir: Some(runtime_tmp.path()),
                })?
            }
            crate::kernels::KernelEngine::Gecko => crate::gecko_launcher::spawn(
                &crate::gecko_launcher::GeckoLaunchSpec {
                    binary_path: &core,
                    profile_dir: &dir,
                    runtime_tmp_dir: runtime_tmp.path(),
                    major_version: resolved_kernel.major_version,
                    persona: &persona,
                    context: &ctx,
                    relay_port,
                    start_urls: &start_urls,
                    background,
                    overrides: &profile.overrides,
                    restrictions,
                },
            )?,
        };
        if let Err(e) = relay_task.authorize_browser(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }

        let pid = child.id();
        let browser_elevated = fury_platform::inspect_pid_privilege(pid)
            .map(|p| p.elevated)
            .unwrap_or(false);

        // The address a script attaches to, if one was asked for.
        //
        // Read from the file rather than guessed: line one is the port, line two
        // is the browser's WebSocket path, and both are what Puppeteer's
        // connect_over_cdp wants. Absent after a second and a half means the
        // core refused the flag — deny_cdp does exactly that — and the answer
        // says so by carrying no endpoint rather than a wrong one.
        let cdp_endpoint = if wants_cdp {
            devtools_endpoint(&dir).await
        } else {
            None
        };
        // Only for a profile this machine owns. A team profile's last-opened
        // time belongs to the server, which already records the launch in its
        // audit log when the lock is taken.
        if !from_server {
            self.store.touch_opened(&profile.id).await?;
            crate::launch_guard::record_successful_launch_baseline(
                &self.store,
                &profile.id,
                &baseline_snapshot,
            )
            .await?;
        }

        // Already beating since the launch began; the running entry owns it now.
        let heartbeat = heartbeat_guard.0.take();
        gw_unbind_guard.gw = None;
        wfp_guard.armed = false;

        self.running.lock().await.insert(
            profile.id.clone(),
            Running {
                child,
                profile_id: profile.id.clone(),
                relay_port,
                ws_endpoint: cdp_endpoint.as_ref().map(|(_, ws)| ws.clone()),
                background,
                via_gateway,
                restrictions,
                relay: relay_task,
                wfp: Arc::clone(&self.wfp),
                wfp_enforced,
                runtime_tmp: Some(runtime_tmp),
                server: server.map(|s| (s, pulled_version)),
                profile_key,
                key_generation,
                lock_token,
                heartbeat,
            },
        );

        // Written only once the browser is actually up: a marker recorded for a
        // launch that failed would refuse the next, correct one.
        //
        // It goes inside the profile directory, so it travels in the bundle. A
        // colleague unpacking it finds the fingerprint of the key they are about
        // to derive — matching, when they hold the current organisation key, and
        // not matching when the key has been replaced since. The second case is
        // the one worth catching, and this is what catches it.
        if let Some(key) = os_crypt_key.as_ref() {
            let id = fury_shared::keys::key_fingerprint(key);
            if let Err(e) = std::fs::write(&key_marker, &id) {
                tracing::warn!(error = %e, "could not record the cookie key id");
            }
        }

        tracing::info!(
            profile = %profile.name,
            kernel_id = %resolved_kernel.id,
            engine = ?resolved_kernel.engine,
            pid,
            relay_port,
            wfp_enforced,
            browser_elevated,
            "launched"
        );
        // The probe address travels with the launch result and is kept on the
        // running entry, so "what does a site see in this profile" can be
        // opened later without a second launch. See docs/16, 5.16.
        let mut out = serde_json::json!({
            "pid": pid,
            "relay_port": relay_port,
            "probe_url": probe_url,
            "wfp_enforced": wfp_enforced,
            "browser_elevated": browser_elevated,
        });
        if let Some((port, ws)) = cdp_endpoint {
            out["debug_port"] = serde_json::json!(port);
            out["ws_endpoint"] = serde_json::json!(ws);
            // Both names, because the two libraries people actually use spell
            // it differently and neither accepts the other's.
            out["ws"] = serde_json::json!({ "puppeteer": ws, "selenium": ws });
        }
        Ok(out)
    }

    async fn stop(&self, profile_id: &str) -> anyhow::Result<serde_json::Value> {
        // A browser that closes leaves the synchronised group; its socket is
        // about to die anyway, and a member with no browser is a target that
        // swallows every mirrored action.
        self.mirror.leave(profile_id).await;
        // Taken out of the map before the upload, which can take a while: the
        // list must stop reporting it as open the moment the browser is gone.
        let mut entry = {
            let mut running = self.running.lock().await;
            match running.remove(profile_id) {
                Some(e) => e,
                None => return Ok(serde_json::json!({ "stopped": false })),
            }
        };
        // Terminate, not kill. Chromium flushes its cookie jar on exit, and a
        // profile directory taken from a SIGKILLed browser holds the last write
        // it happened to manage rather than the session the operator just
        // finished.
        //
        // This used to apply only when there was a server to upload to, on the
        // reasoning that a local profile has nothing to push. It has something
        // to LOSE: the directory is the account. Measured — an import that
        // wrote two cookies over CDP and closed the profile exported zero
        // afterwards, because the browser never got to write them down. Local
        // profiles were quietly dropping the tail of every session.
        //
        // `ask_to_close` is a SIGHUP on macOS and a WM_CLOSE on Windows; see
        // fury_platform::process for why it is a function both platforms have
        // to implement rather than a `#[cfg(unix)]` one of them can skip.
        let asked = fury_platform::ask_to_close(&entry.child);
        let close_started = std::time::Instant::now();
        // Bounded: a browser that will not close must not hold the UI.
        let mut exited = false;
        for _ in 0..50 {
            if entry.child.try_wait()?.is_some() {
                exited = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        // Said either way. A kill loses whatever the browser had not written
        // yet, and "closing took ten seconds and the cookies were gone" is a
        // report that needs this line to be explained rather than guessed at.
        let close_ms = close_started.elapsed().as_millis() as u64;
        if exited {
            tracing::info!(profile = %profile_id, asked, close_ms, "browser closed");
        } else {
            tracing::warn!(
                profile = %profile_id,
                asked,
                close_ms,
                "the browser did not close when asked and was killed; what it had not written yet is lost"
            );
        }
        let _ = entry.child.kill();
        let _ = entry.child.wait();

        // Its copy of the core goes too, so Finder's Open With does not list a
        // Fury per profile (dock.rs). Not awaited: closing does not wait on it.
        // A few seconds late because the browser's helpers run from the same
        // copy and can outlive it briefly; tidy leaves a copy anything still
        // runs from, and the next close or start picks it up.
        #[cfg(target_os = "macos")]
        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let _ = tokio::task::spawn_blocking(crate::dock::tidy).await;
        });

        // The lock stops being renewed the moment the browser is gone, not when
        // the next request happens to notice.
        if let Some(beat) = entry.heartbeat.take() {
            beat.abort();
        }

        // The relay goes with the browser whatever happens next -- including a
        // failed upload, which used to return before this line and leave a port
        // forwarding to the customer's proxy with nothing behind it.
        entry.relay.shutdown();
        entry.relay.terminate_browser_job();
        self.wfp.unregister_profile(profile_id);
        if entry.via_gateway {
            self.net_gateway.unbind_profile_if_running(profile_id).await;
        }
        drop(entry.runtime_tmp.take());

        let mut pushed = serde_json::Value::Null;
        let mut wiped = false;
        if let Some((srv, base)) = entry.server.take() {
            // A server launch always carries a lock; the pair is set together at
            // launch. Refusing here rather than uploading without one keeps the
            // impossible case from becoming an unauthenticated write.
            let token = entry.lock_token.take().ok_or_else(|| {
                anyhow::anyhow!("this profile was launched against a server without a lock")
            })?;
            let sealer = match entry.profile_key {
                Some(key) => crate::bundle::Sealer::Shared {
                    key,
                    vault: Some(self.store.vault()),
                },
                None => crate::bundle::Sealer::Machine(self.store.vault()),
            };
            // Timed and sized, both halves, as the pull is. A tester called
            // closing a team profile slow, 01.10.2026, and the log had nothing
            // to say about it: the pull was measured, the push never was.
            let pack_started = std::time::Instant::now();
            let pushed_result = match crate::bundle::pack(&paths::profile_dir(profile_id), &sealer) {
                Ok(sealed) => {
                    let pack_ms = pack_started.elapsed().as_millis() as u64;
                    let push_started = std::time::Instant::now();
                    let result = srv
                        .push_bundle(
                            profile_id,
                            &sealed.bytes,
                            &sealed.wrapped_key,
                            &sealed.sha256,
                            base,
                            &token,
                            entry.key_generation,
                        )
                        .await;
                    let push_ms = push_started.elapsed().as_millis() as u64;
                    match &result {
                        Ok(version) => tracing::info!(
                            profile = %profile_id,
                            version,
                            bytes = sealed.bytes.len(),
                            pack_ms,
                            push_ms,
                            "pushed bundle"
                        ),
                        Err(e) => tracing::warn!(
                            profile = %profile_id,
                            bytes = sealed.bytes.len(),
                            pack_ms,
                            push_ms,
                            error = format!("{e:#}"),
                            "push failed"
                        ),
                    }
                    result
                }
                Err(e) => Err(e),
            };

            // And hand the lock back, after the bundle and not before: the push
            // is what the lock authorises, so releasing first would be racing
            // ourselves for it.
            //
            // The unsent-session marker follows the outcome: set when this
            // machine is left holding work the server lacks, gone once they
            // agree. See unsynced.rs.
            match &pushed_result {
                Ok(version) => {
                    crate::unsynced::clear(profile_id);
                    if entry.restrictions.wipe_on_exit {
                        wiped = wipe_unpacked_profile_dir(profile_id).await;
                    } else {
                        crate::unsynced::record_held(profile_id, *version);
                    }
                }
                Err(_) => crate::unsynced::mark(profile_id, base),
            }

            // Also after a push that FAILED. It used to return first, and the
            // lock then sat on the server until it lapsed, ninety seconds after
            // the heartbeat stopped: every colleague saw the profile "in use"
            // for a browser closed a minute and a half ago, which is how a
            // tester described it on 27.09.2026. Holding it protects nothing --
            // it lapses anyway -- and the work stays on this machine either
            // way; the error below says so.
            if let Err(e) = srv.release_lock(profile_id, &token).await {
                tracing::warn!(profile = %profile_id, error = %e, "could not release the lock");
            }
            pushed = serde_json::json!(pushed_result?);
        }
        Ok(serde_json::json!({ "stopped": true, "uploaded_version": pushed, "wiped": wiped }))
    }

    fn system_isolation_status(&self) -> serde_json::Value {
        let strict_enabled = crate::client_net::current().strict_system_isolation;
        let avail = fury_platform::wfp::probe_availability();
        let active = self.wfp.active_strict_count();
        let mode = if strict_enabled {
            "strict_wfp"
        } else {
            "portable"
        };
        serde_json::json!({
            "mode": mode,
            "strict_enabled": strict_enabled,
            "os_supported": avail.supported_os,
            "elevated": avail.elevated,
            "wfp_available": avail.bfe_accessible,
            "active_wfp_profiles": active,
            "browser_deelevate_active": avail.elevated,
            "reason": avail.reason,
        })
    }
}

fn browser_app_paths(
    engine: crate::kernels::KernelEngine,
    binary_path: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let mut paths = vec![binary_path.to_path_buf()];
    if engine == crate::kernels::KernelEngine::Gecko {
        if let Some(dir) = binary_path.parent() {
            let plugin_container = dir.join(if cfg!(windows) {
                "plugin-container.exe"
            } else {
                "plugin-container"
            });
            if plugin_container.is_file() {
                paths.push(plugin_container);
            }
        }
    }
    paths
}

async fn wipe_unpacked_profile_dir(profile_id: &str) -> bool {
    let dir = paths::profile_dir(profile_id);
    if !dir.exists() {
        crate::unsynced::clear_held(profile_id);
        return true;
    }
    let mut wiped = false;
    for attempt in 0..5 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                wiped = true;
                break;
            }
            Err(e) if attempt < 4 => {
                tracing::debug!(profile = %profile_id, attempt, error = %e, "retrying wipe_on_exit cleanup");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(e) => {
                tracing::warn!(profile = %profile_id, error = %e, dir = %dir.display(), "wipe_on_exit failed to remove profile dir");
                break;
            }
        }
    }
    if wiped {
        crate::unsynced::clear_held(profile_id);
    }
    wiped
}

/// A config the core will start with, for a browser that loads no page.
///
/// The profile's own persona and seed, so it is a config the core has already
/// accepted, with nothing asked of the proxy: the timezone and languages a
/// launch takes from the exit are fixed here, because no site will see them.
fn quiet_config(profile: &Profile) -> anyhow::Result<(serde_json::Value, String)> {
    let persona = crate::personas::load(&profile.persona_id)?;
    let mut persona = profile
        .overrides
        .apply(&persona, &crate::personas::all())
        .map_err(|errs| {
            anyhow::anyhow!(
                "the machine settings of this profile describe a machine that does not exist:\n  {}",
                errs.join("\n  ")
            )
        })?;
    crate::personas::fit_to_host(&mut persona, profile.overrides.cores.is_some());
    let mut ctx = fury_shared::persona::ProfileContext {
        timezone: "UTC".into(),
        languages: vec!["en-US".into(), "en".into()],
        ui_locale: "en-US".into(),
        geolocation: None,
        chrome_major: crate::CHROME_MAJOR,
        chrome_full_version: crate::CHROME_FULL_VERSION.to_string(),
    };
    profile.overrides.apply_context(&mut ctx);
    let ui_locale = ctx.ui_locale.clone();
    let mut config = persona.derive_core_config(profile.fp_seed as u64, &ctx);
    profile.overrides.apply_config(&mut config);
    Ok((config, ui_locale))
}

/// Where Chromium wrote the port it chose, and the browser's WebSocket path.
///
/// Polled rather than waited on once: the file appears a moment after the
/// process does, and how long that takes depends on whether the profile
/// directory is cold.
pub(crate) async fn devtools_endpoint(profile_dir: &std::path::Path) -> Option<(u16, String)> {
    let path = profile_dir.join("DevToolsActivePort");
    // Twenty seconds, because that is what a cold start costs: a fresh profile
    // directory, a first run, and a machine doing other things. Measured at
    // about six on a warm one, and the first version waited one and a half and
    // reported no endpoint for a browser that was about to publish one.
    //
    // The file survives a previous run, so a stale one would be read as this
    // run's. Removed before the browser starts — see `launch`.
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut lines = text.lines();
        let (Some(port), Some(ws_path)) = (lines.next(), lines.next()) else {
            continue;
        };
        let Ok(port) = port.trim().parse::<u16>() else {
            continue;
        };
        return Some((port, format!("ws://127.0.0.1:{port}{}", ws_path.trim())));
    }
    None
}

/// One list file, with the name checked rather than trusted.
///
/// The name comes from a caller and is joined onto a path, so anything that
/// could climb out of the directory is refused here rather than sanitised —
/// sanitising invents a name the caller did not ask for.
fn blocklist_path(name: &str) -> anyhow::Result<std::path::PathBuf> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    if !ok {
        anyhow::bail!("a blocklist name may only be letters, digits, - and _");
    }
    Ok(paths::blocklists_dir().join(format!("{name}.txt")))
}

fn gateway_probe_json(
    ok: bool,
    error: Option<String>,
    latency_ms: Option<i64>,
    udp_supported: bool,
    exit: Option<&crate::net_gateway::GatewayExitProfile>,
) -> serde_json::Value {
    serde_json::json!({
        "ok": ok,
        "error": error,
        "latency_ms": latency_ms,
        "udp_supported": udp_supported,
        "ip": exit.map(|e| e.ip.as_str()).filter(|s| !s.is_empty()),
        "country": exit.map(|e| e.country.as_str()).filter(|s| !s.is_empty()),
        "country_code": exit.map(|e| e.country_code.as_str()).filter(|s| !s.is_empty()),
        "city": exit.map(|e| e.city.as_str()).filter(|s| !s.is_empty()),
        "timezone": exit.map(|e| e.timezone.as_str()).filter(|s| !s.is_empty()),
        "org": exit.map(|e| e.isp.as_str()).filter(|s| !s.is_empty()),
        "asn": exit.map(|e| e.asn.as_str()).filter(|s| !s.is_empty()),
        "ip_type": exit.map(|e| e.ip_type.as_str()).filter(|s| !s.is_empty()),
    })
}

fn parse_subscription_userinfo(header: &str) -> Option<crate::net_gateway::SubscriptionUserInfo> {
    let mut info = crate::net_gateway::SubscriptionUserInfo {
        upload: 0,
        download: 0,
        total: 0,
        expire: 0,
    };
    let mut matched = false;
    for part in header.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        let Ok(val) = v.trim().parse::<i64>() else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "upload" => {
                info.upload = val;
                matched = true;
            }
            "download" => {
                info.download = val;
                matched = true;
            }
            "total" => {
                info.total = val;
                matched = true;
            }
            "expire" => {
                info.expire = val;
                matched = true;
            }
            _ => {}
        }
    }
    matched.then_some(info)
}

fn read_templates() -> serde_json::Value {
    std::fs::read_to_string(paths::templates_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!([]))
}

fn write_templates(list: &[serde_json::Value]) -> anyhow::Result<()> {
    paths::ensure_data_dir()?;
    let path = paths::templates_file();
    // Written beside and renamed over: a crash mid-write leaves the old file,
    // not half of the new one.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Every named list, unioned into one. A name that no longer exists is skipped
/// rather than fatal: deleting a list must not make the profiles that referred
/// to it unlaunchable.
fn load_blocklists(names: &[String]) -> crate::blocklist::Blocklist {
    // One file at a time, then merged — not concatenated. An `@allow-only`
    // directive applies to the file it is in; pasted together, it would turn
    // the next file's blocked domains into permitted ones.
    let mut all = crate::blocklist::Blocklist::default();
    for name in names {
        if let Ok(path) = blocklist_path(name) {
            if let Ok(body) = std::fs::read_to_string(&path) {
                all.merge(crate::blocklist::Blocklist::parse(&body));
            }
        }
    }
    all
}

/// Every `@local` list in this machine's list directory, unioned. Applied to
/// every launch on this machine, so nobody has to tick one on each profile and
/// a team profile, which has no lists of its own here, gets them too.
fn load_local_lists() -> crate::blocklist::Blocklist {
    let mut all = crate::blocklist::Blocklist::default();
    let Ok(entries) = std::fs::read_dir(paths::blocklists_dir()) else { return all };
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        if let Ok(body) = std::fs::read_to_string(&path) {
            let list = crate::blocklist::Blocklist::parse(&body);
            if list.is_local() {
                all.merge(list);
            }
        }
    }
    all
}

/// Patch 0071: the exit address a page's srflx candidate carries, and the mDNS
/// name of its host candidate.
///
/// IPv4 only, because a srflx candidate is what an IPv4 NAT answers; an IPv6
/// exit, or none, leaves the profile gathering no candidates, as before 0071.
/// The name is new on every launch and the same for every frame of one, which
/// is how a stock Chrome's mDNS responder behaves.
fn add_webrtc_exit(config: &mut serde_json::Value, exit_ip: Option<&str>) {
    let Some(ip) = exit_ip.filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()) else {
        return;
    };
    let Some(webrtc) = config.get_mut("webrtc").and_then(|v| v.as_object_mut()) else {
        return;
    };
    let name = uuid::Builder::from_random_bytes(rand::random()).into_uuid();
    webrtc.insert("publicIp".into(), serde_json::json!(ip));
    webrtc.insert("hostName".into(), serde_json::json!(format!("{name}.local")));
}

/// What `extensions.install` and `extensions.install_many` were handed: a .crx
/// or a .zip as base64 (`crx_b64`, the name it had when only a .crx was taken,
/// or `package_b64`), a folder as `files` -- `[{ "path", "b64" }]`, each path
/// relative to the folder chosen -- or a `path` on this machine.
///
/// Bytes rather than paths because the desktop has no native file dialog: a
/// file or folder chosen in the webview is bytes in JavaScript, not a path the
/// agent could open, and an extension is a few megabytes, which the pipe
/// carries without ceremony.
fn extension_source(params: &serde_json::Value) -> anyhow::Result<crate::ext::Source> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let bytes = match params.get("package_b64").or_else(|| params.get("crx_b64")).and_then(|v| v.as_str()) {
        Some(text) => Some(b64.decode(text).map_err(|e| anyhow::anyhow!("the package is not base64: {e}"))?),
        None => match params.get("path").and_then(|v| v.as_str()) {
            Some(path) => Some(std::fs::read(path).map_err(|e| anyhow::anyhow!("reading {path}: {e}"))?),
            None => None,
        },
    };
    let files = match params.get("files").and_then(|v| v.as_array()) {
        Some(list) => Some(
            list.iter()
                .map(|f| {
                    let path = f.get("path").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("a file without a path"))?;
                    let data = f.get("b64").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("a file without contents"))?;
                    let data = b64.decode(data).map_err(|e| anyhow::anyhow!("{path} is not base64: {e}"))?;
                    Ok((path.to_string(), data))
                })
                .collect::<anyhow::Result<Vec<_>>>()?,
        ),
        None => None,
    };
    crate::ext::Source::new(bytes, files, &paths::extension_keys_file())
}

fn str_param(params: &serde_json::Value, name: &str) -> anyhow::Result<String> {
    params
        .get(name)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("missing parameter {name:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_with_an_ipv4_exit_gives_webrtc_its_address_and_a_fresh_name() {
        let base = serde_json::json!({ "webrtc": { "ipHandlingPolicy": "disable_non_proxied_udp" } });

        let mut a = base.clone();
        add_webrtc_exit(&mut a, Some("203.0.113.7"));
        assert_eq!(a["webrtc"]["publicIp"], "203.0.113.7");
        let name = a["webrtc"]["hostName"].as_str().unwrap().to_string();
        let uuid = name.strip_suffix(".local").expect("an mDNS name ends in .local");
        assert_eq!(uuid::Uuid::parse_str(uuid).unwrap().get_version_num(), 4, "{name}");
        assert_eq!(uuid, uuid.to_lowercase(), "Chrome writes it in lower case");
        assert_eq!(a["webrtc"]["ipHandlingPolicy"], "disable_non_proxied_udp", "the policy stays");

        let mut b = base.clone();
        add_webrtc_exit(&mut b, Some("203.0.113.7"));
        assert_ne!(b["webrtc"]["hostName"], a["webrtc"]["hostName"], "a new name per launch");

        // No answer, or an IPv6 exit: nothing is added, and the profile gathers
        // no candidates as before.
        for exit in [None, Some("2001:db8::1"), Some("not an address")] {
            let mut c = base.clone();
            add_webrtc_exit(&mut c, exit);
            assert_eq!(c, base, "{exit:?}");
        }
    }

    #[test]
    fn a_coordinate_is_taken_or_refused_but_never_repaired() {
        assert_eq!(parse_location("60.1695,24.9354"), Some((60.1695, 24.9354)));
        // ipinfo sends it with no space; other checkers pad it. Both are the
        // same place and both must parse, because a profile that silently
        // reports the host machine's position because of a space is exactly the
        // failure this whole field exists to prevent.
        assert_eq!(parse_location("  -33.87, 151.21 "), Some((-33.87, 151.21)));
        assert_eq!(parse_location("0,0"), Some((0.0, 0.0)));

        // Refused rather than clamped or reordered. A checker that answers with
        // a longitude where the latitude goes is a checker we do not understand,
        // and using half of what it said is how a profile ends up somewhere its
        // address is not.
        assert_eq!(parse_location("900,10"), None);
        assert_eq!(parse_location("24.9354,60.1695,7"), None);
        assert_eq!(parse_location("60.1695"), None);
        assert_eq!(parse_location("Helsinki"), None);
        assert_eq!(parse_location(""), None);
    }

    #[test]
    fn start_urls_open_on_every_launch_and_the_start_page_once() {
        let tmp = std::env::temp_dir().join(format!("fury-su-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // First launch: what the profile asks for.
        assert_eq!(
            start_urls_for(&tmp, &["https://shop.example/".to_string()], "http://fury.invalid/t/"),
            vec!["https://shop.example/".to_string()]
        );
        // First launch with nothing configured: the page that proves the
        // disguise and the exit are working.
        assert_eq!(start_urls_for(&tmp, &[], "http://fury.invalid/t/"), vec!["http://fury.invalid/t/".to_string()]);

        // Once the browser has been here: the pages the profile is set to open
        // still open, the start page does not.
        std::fs::create_dir_all(tmp.join("Default").join("Sessions")).unwrap();
        assert_eq!(
            start_urls_for(&tmp, &["https://shop.example/".to_string()], "http://fury.invalid/t/"),
            vec!["https://shop.example/".to_string()]
        );
        assert!(start_urls_for(&tmp, &[], "http://fury.invalid/t/").is_empty());
        std::fs::remove_dir(tmp.join("Default").join("Sessions")).unwrap();
        std::fs::create_dir_all(tmp.join("Default").join("Sessions_Encrypted")).unwrap();
        assert!(start_urls_for(&tmp, &[], "http://fury.invalid/t/").is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_missing_parameter_is_named() {
        let err = str_param(&serde_json::json!({}), "project_id").unwrap_err();
        assert!(err.to_string().contains("project_id"));
    }

    #[test]
    fn responses_omit_the_half_that_did_not_happen() {
        // The shell distinguishes success from failure by which key is present,
        // so serialising both would make every error look like a success.
        let ok = Response { id: 1, ok: Some(serde_json::json!({})), err: None, code: None };
        let text = serde_json::to_string(&ok).unwrap();
        assert!(text.contains("\"ok\""));
        assert!(!text.contains("\"err\""));

        let bad = Response { id: 2, ok: None, err: Some("no".into()), code: None };
        let text = serde_json::to_string(&bad).unwrap();
        assert!(text.contains("\"err\""));
        assert!(!text.contains("\"ok\""));
        // An uncoded failure carries no code at all, rather than a null the
        // shell would have to tell from an absent one.
        assert!(!text.contains("\"code\""));
    }

    /// The shell translates on `code` and falls back to `err`. A refusal that
    /// dropped its code on the way out would be an English sentence in a
    /// Russian window — which is exactly what the no-proxy refusal was.
    #[test]
    fn a_coded_refusal_carries_its_name_to_the_shell() {
        let e: anyhow::Error = Coded {
            code: "err.noProxy",
            message: "this profile has no proxy".into(),
        }
        .into();
        let r = Response {
            id: 3,
            ok: None,
            err: Some(e.to_string()),
            code: e.downcast_ref::<Coded>().map(|c| c.code),
        };
        let text = serde_json::to_string(&r).unwrap();
        assert!(text.contains("err.noProxy"), "{text}");
        assert!(text.contains("this profile has no proxy"), "{text}");
    }

    /// The same, for a profile a bulk action could not take: warming one with
    /// no proxy showed the English sentence beside the translated banner.
    #[test]
    fn a_bulk_refusal_keeps_its_code() {
        let e: anyhow::Error = Coded {
            code: "err.noProxy",
            message: "this profile has no proxy".into(),
        }
        .into();
        let r = refusal("p1", &e);
        assert_eq!(r["code"], "err.noProxy");
        assert_eq!(r["reason"], "this profile has no proxy");
        assert!(refusal("p1", &anyhow::anyhow!("plain"))["code"].is_null());
    }
}

#[cfg(test)]
mod blocklist_name_tests {
    /// The name is joined onto a path, so it is checked rather than trusted.
    /// Sanitising would be worse than refusing: it invents a file name the
    /// caller did not ask for and then writes to it.
    #[test]
    fn a_name_that_could_climb_out_of_the_directory_is_refused() {
        for bad in ["../secrets", "a/b", "..", "", "with space", "quote\"", "a".repeat(65).as_str()] {
            assert!(super::blocklist_path(bad).is_err(), "accepted {bad:?}");
        }
        for good in ["easylist", "my_list", "ads-2026", "A1"] {
            let p = super::blocklist_path(good).expect(good);
            assert_eq!(p.extension().unwrap(), "txt");
            assert!(p.parent().unwrap().ends_with("blocklists"), "{p:?}");
        }
    }

    /// Deleting a list must not make the profiles that named it unlaunchable.
    #[test]
    fn a_name_that_no_longer_exists_is_skipped_rather_than_fatal() {
        let list = super::load_blocklists(&[
            "definitely-not-there".to_string(),
            "../../etc/hosts".to_string(),
        ]);
        assert!(list.is_empty());
    }
}

#[cfg(test)]
mod exit_check_tests {
    /// The exit check must not work when the proxy does not.
    ///
    /// It asks a third party where the traffic comes out, and the only thing
    /// that makes that acceptable is that the question travels through the
    /// proxy: the third party sees the exit's address, never the operator's.
    /// The way that stops being true is a client built without the proxy — a
    /// one-line mistake that leaves every check working, faster, and reporting
    /// the host machine's own country as if it were the exit's.
    ///
    /// So the test is the negative one. A dead proxy must produce a failure; a
    /// check that succeeds through a port with nothing behind it went direct.
    /// The shell quitting with a profile open must not take the profile's
    /// agent with it: the agent waits for the browser, a shell or launch that
    /// comes back cancels the wait, and once the browser is gone it is idle.
    /// A `sleep` stands in for the browser; the reaper's exit is not run here.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn quitting_the_shell_waits_for_open_profiles() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-quit-test-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        // SAFETY: the mutex above is what makes this single-threaded.
        unsafe { std::env::set_var("FURY_HOME", &home) };
        let agent = super::Agent::new().await.expect("an agent in a scratch home");
        #[cfg(windows)]
        let child = fury_platform::ManagedChild::from(
            std::process::Command::new("cmd")
                .args(["/C", "ping -n 2 127.0.0.1 >nul"])
                .spawn()
                .unwrap(),
        );
        #[cfg(not(windows))]
        let child = fury_platform::ManagedChild::from(
            std::process::Command::new("sleep").arg("1").spawn().unwrap(),
        );
        agent.running.lock().await.insert(
            "p1".into(),
            super::Running {
                child,
                profile_id: "p1".into(),
                server: None,
                profile_key: None,
                key_generation: None,
                lock_token: None,
                heartbeat: None,
                relay_port: 0,
                ws_endpoint: None,
                background: false,
                via_gateway: false,
                restrictions: fury_shared::rbac::LaunchRestrictions::for_perms(
                    fury_shared::rbac::PermSet::full_profile_work(),
                ),
                relay: crate::relay::RelayHandle::dummy_for_test(),
                wfp: std::sync::Arc::clone(&agent.wfp),
                wfp_enforced: false,
                runtime_tmp: None,
            },
        );
        let flag = || agent.exit_when_idle.load(std::sync::atomic::Ordering::SeqCst);

        let r = agent.dispatch("agent.shutdown", serde_json::json!({ "when_idle": true })).await.unwrap();
        assert_eq!(r["stopping"], false, "{r}");
        assert!(flag(), "an open profile should make the agent wait, not go");
        assert!(!agent.idle().await);

        agent.dispatch("status", serde_json::json!({})).await.unwrap();
        assert!(!flag(), "the shell coming back must cancel the wait");

        agent.dispatch("agent.shutdown", serde_json::json!({ "when_idle": true })).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert!(flag());
        assert!(agent.idle().await, "the browser is gone; the reaper may let the agent go");
        std::fs::remove_dir_all(&home).ok();
    }

    /// 8 GB is where a new Windows profile on a 16 GB machine starts. The other
    /// half is the one that matters more: a profile that already exists keeps the
    /// machine it has, because a warmed account must not change under its owner.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn only_a_new_windows_profile_starts_on_8_gb() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-memory-test-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        // SAFETY: the mutex above is what makes this single-threaded.
        unsafe { std::env::set_var("FURY_HOME", &home) };
        let agent = super::Agent::new().await.expect("an agent in a scratch home");
        let of = |os: &str| -> &'static str {
            let found = crate::personas::all().into_iter().find(|p| p.os.name == os && p.memory_gb == 16);
            Box::leak(found.expect("a machine on 16 GB").id.into_boxed_str())
        };
        let (windows, mac) = (of("Windows"), of("macOS"));
        let row = |id: &str, name: &str, persona: &str, overrides: serde_json::Value| {
            serde_json::json!({
                "id": id, "project_id": null, "name": name, "notes": "", "tags": [], "status": "",
                "persona_id": persona, "fp_seed": 0, "proxy": null, "proxy_id": null,
                "timezone": null, "languages": null, "overrides": overrides,
                "start_urls": [], "allow_no_proxy": false, "last_opened_at": null,
            })
        };
        let make = |name: &'static str, persona: &'static str, overrides: serde_json::Value| {
            let body = row("", name, persona, overrides);
            let agent = &agent;
            async move {
                agent.dispatch("profiles.upsert", body).await.unwrap()["id"].as_str().unwrap().to_string()
            }
        };
        let memory = |id: String| {
            let agent = &agent;
            async move {
                let all = agent.dispatch("profiles.list", serde_json::json!({})).await.unwrap();
                let found = all.as_array().unwrap().iter().find(|p| p["id"] == id.as_str()).cloned();
                found.unwrap()["overrides"]["memory_gb"].as_u64()
            }
        };

        let fresh = make("new", windows, serde_json::json!({})).await;
        assert_eq!(memory(fresh.clone()).await, Some(8));
        let chosen = make("chosen", windows, serde_json::json!({ "memory_gb": 16 })).await;
        assert_eq!(memory(chosen).await, Some(16), "a value somebody picked stays");
        let mac = make("mac", mac, serde_json::json!({})).await;
        assert_eq!(memory(mac).await, None, "macOS is left alone");

        // What every profile made before this looks like: no override at all.
        let row_old = row(&fresh, "old", windows, serde_json::json!({}));
        agent.dispatch("profiles.upsert", row_old.clone()).await.unwrap();
        assert_eq!(memory(fresh.clone()).await, None, "an edit must not hand it a new machine");
        agent.dispatch("profiles.upsert", row_old).await.unwrap();
        assert_eq!(memory(fresh.clone()).await, None);

        let copies = agent
            .dispatch("profiles.clone", serde_json::json!({ "id": fresh, "count": 1 }))
            .await
            .unwrap();
        let copy = copies["created"][0].as_str().unwrap().to_string();
        assert_eq!(memory(copy).await, Some(8), "a copy is a new machine");
        assert_eq!(memory(fresh).await, None, "and its source does not move");

        let many = agent
            .dispatch(
                "profiles.createMany",
                serde_json::json!({ "count": 2, "name_pattern": "m {n}", "template": row("", "m", windows, serde_json::json!({})) }),
            )
            .await
            .unwrap();
        for id in many["created"].as_array().unwrap() {
            assert_eq!(memory(id.as_str().unwrap().to_string()).await, Some(8));
        }

        let preview = |is_new: bool| {
            let agent = &agent;
            async move {
                let spec = serde_json::json!({ "persona_id": windows, "fp_seed": 1, "is_new": is_new, "overrides": {} });
                agent.dispatch("profile.preview", spec).await.unwrap()["base"]["memory_gb"].as_u64()
            }
        };
        assert_eq!(preview(true).await, Some(8), "the dialog says what saving will store");
        assert_eq!(preview(false).await, Some(16));
        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    async fn a_dead_proxy_means_no_answer_rather_than_a_direct_one() {
        // Port 9 discards. Nothing is listening for SOCKS5 there.
        let err = super::Agent::resolve_exit(Some(crate::parse_upstream("socks5://127.0.0.1:9").unwrap()), None)
            .await
            .expect_err("the exit check answered through a proxy that does not exist");
        let msg = err.to_string();
        assert!(
            msg.contains("error")
                || msg.contains("connect")
                || msg.contains("refused")
                || msg.contains("timed out"),
            "failed for an unclear reason: {msg}"
        );
    }
}

#[cfg(test)]
mod double_launch_tests {
    /// A second launch of a profile whose first launch has not finished is
    /// refused, not run beside it.
    ///
    /// "Already open" was checked at the start of a launch and the profile
    /// entered the open set only once its browser had spawned, seconds later:
    /// the exit check, a bundle pull and the clone all lie between. Two
    /// launches in that window both passed, and started two browsers on one
    /// user-data-dir -- how a cookie jar is corrupted -- each re-making the
    /// profile's Dock copy under it (a tester found two in one folder,
    /// 20.11.2026). Here the first launch hangs in its exit check, on a proxy
    /// that accepts and never answers, and the second is asked meanwhile.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_launch_in_flight_refuses_a_second_one() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-double-launch-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        let exe = std::env::current_exe().unwrap();
        // SAFETY: the mutex above is what makes this single-threaded.
        unsafe {
            std::env::set_var("FURY_HOME", &home);
            // Exists and is never run: the launch is stopped long before.
            std::env::set_var("FURY_CORE", &exe);
        }
        let agent = super::Agent::new().await.expect("an agent in a scratch home");

        // A proxy that takes the connection and says nothing.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        let hold = tokio::spawn(async move {
            let mut kept = Vec::new();
            while let Ok((s, _)) = silent.accept().await {
                kept.push(s);
            }
        });
        let persona = crate::personas::all().into_iter().next().expect("a persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-double", "project_id": null, "name": "double", "notes": "", "tags": [],
            "persona_id": persona, "fp_seed": 1, "proxy_id": "px",
            "proxy": {
                "id": "px", "name": "px", "kind": "socks5", "host": "127.0.0.1", "port": port,
                "username": null, "password": null, "last_country": null, "last_ip": null,
                "last_timezone": null, "last_location": null, "rotate_url": null, "checker_url": null
            },
            "timezone": null, "languages": null, "start_urls": [], "last_opened_at": null
        }))
        .unwrap();
        let launch = || agent.launch("p-double", None, None, Some(profile.clone()), None, None, false, false, false);

        // Boxed, so that dropping it below drops the launch and not a pin.
        let mut first = Box::pin(launch());
        // Far enough in to be waiting on the proxy.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), &mut first).await.is_err(),
            "the first launch should still be waiting on the silent proxy"
        );
        let second = tokio::time::timeout(std::time::Duration::from_secs(2), launch())
            .await
            .expect("the second launch must answer at once, not wait on the proxy too");
        let err = format!("{:#}", second.expect_err("a second launch of a profile being opened"));
        assert!(err.contains("already open"), "{err}");

        // A launch that goes away -- here dropped, in life failed -- frees the
        // profile: the next one gets as far as the proxy again.
        drop(first);
        let third = tokio::time::timeout(std::time::Duration::from_millis(500), launch()).await;
        assert!(
            third.is_err(),
            "after the first launch is gone, a new one must be let through: {:?}",
            third.map(|r| r.map_err(|e| format!("{e:#}")))
        );

        hold.abort();
        // SAFETY: as above.
        unsafe { std::env::remove_var("FURY_CORE") };
        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    async fn broken_proxy_reference_refuses_launch_even_when_allow_no_proxy_is_true() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-broken-proxy-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        unsafe {
            std::env::set_var("FURY_HOME", &home);
        }
        let agent = super::Agent::new().await.expect("an agent in a scratch home");
        let persona = crate::personas::all().into_iter().next().expect("a persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-broken-proxy",
            "project_id": null,
            "name": "broken-proxy",
            "notes": "",
            "tags": [],
            "persona_id": persona,
            "fp_seed": 1,
            "proxy_id": "missing-proxy",
            "proxy": null,
            "allow_no_proxy": true,
            "timezone": null,
            "languages": null,
            "start_urls": [],
            "last_opened_at": null
        }))
        .unwrap();

        let err = agent
            .launch("p-broken-proxy", None, None, Some(profile), None, None, false, false, false)
            .await
            .expect_err("broken proxy reference must refuse launch");
        let msg = format!("{err:#}");
        assert!(msg.contains("Fail-Closed") || msg.contains("noProxy"), "{msg}");

        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    async fn dead_static_proxy_refuses_launch_fail_closed() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-dead-proxy-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        let exe = std::env::current_exe().unwrap();
        unsafe {
            std::env::set_var("FURY_HOME", &home);
            std::env::set_var("FURY_CORE", &exe);
        }
        let agent = super::Agent::new().await.expect("an agent in a scratch home");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = listener.local_addr().unwrap().port();
        drop(listener);

        let persona = crate::personas::all().into_iter().next().expect("a persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-dead-proxy",
            "project_id": null,
            "name": "dead-proxy",
            "notes": "",
            "tags": [],
            "persona_id": persona,
            "fp_seed": 1,
            "proxy_id": "px-dead",
            "proxy": {
                "id": "px-dead",
                "name": "px-dead",
                "kind": "socks5",
                "host": "127.0.0.1",
                "port": dead_port,
                "username": null,
                "password": null,
                "last_country": null,
                "last_ip": null,
                "last_timezone": null,
                "last_location": null,
                "rotate_url": null,
                "checker_url": null
            },
            "timezone": null,
            "languages": null,
            "start_urls": [],
            "last_opened_at": null
        }))
        .unwrap();

        let err = agent
            .launch("p-dead-proxy", None, None, Some(profile), None, None, false, false, false)
            .await
            .expect_err("dead static proxy must refuse launch");
        let msg = format!("{err:#}");
        assert!(msg.contains("Fail-Closed"), "{msg}");

        unsafe { std::env::remove_var("FURY_CORE") };
        std::fs::remove_dir_all(&home).ok();
    }

    async fn mock_team_server(
        push_status: u16,
        next_version: i32,
    ) -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let push_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let unlock_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let p_cnt = push_hits.clone();
        let u_cnt = unlock_hits.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let p_cnt = p_cnt.clone();
                let u_cnt = u_cnt.clone();
                tokio::spawn(async move {
                    loop {
                        let mut buf = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let header_end = loop {
                            let n = match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => n,
                            };
                            buf.extend_from_slice(&chunk[..n]);
                            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break pos + 4;
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                        let first_line = head.lines().next().unwrap_or("");
                        let content_len: usize = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        let have_body = buf.len().saturating_sub(header_end);
                        let mut remaining = content_len.saturating_sub(have_body);
                        while remaining > 0 {
                            let to_read = remaining.min(chunk.len());
                            match stream.read(&mut chunk[..to_read]).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => remaining -= n,
                            }
                        }

                        let (status_line, body) = if first_line.contains("/bundle ") {
                            p_cnt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            if push_status == 200 {
                                ("200 OK", format!(r#"{{"version":{next_version}}}"#))
                            } else {
                                ("500 Internal Server Error", r#"{"error":"mock_failure"}"#.into())
                            }
                        } else if first_line.contains("/unlock ") {
                            u_cnt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            ("200 OK", "{}".into())
                        } else {
                            ("404 Not Found", "{}".into())
                        };
                        let resp = format!(
                            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(resp.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), push_hits, unlock_hits, task)
    }

    fn dummy_child() -> fury_platform::ManagedChild {
        #[cfg(windows)]
        {
            fury_platform::ManagedChild::from(
                std::process::Command::new("cmd")
                    .args(["/C", "exit 0"])
                    .spawn()
                    .unwrap(),
            )
        }
        #[cfg(not(windows))]
        {
            fury_platform::ManagedChild::from(std::process::Command::new("true").spawn().unwrap())
        }
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn team_launch_requires_restrictions_and_denies_restricted_cdp() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-team-rbac-launch-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        unsafe { std::env::set_var("FURY_HOME", &home) };
        let agent = super::Agent::new().await.expect("scratch agent");
        let persona = crate::personas::all().into_iter().next().expect("persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-team-rbac", "project_id": null, "name": "team-rbac", "notes": "", "tags": [],
            "persona_id": persona, "fp_seed": 1, "proxy_id": null, "proxy": null,
            "timezone": null, "languages": null, "start_urls": [], "last_opened_at": null
        }))
        .unwrap();

        let srv = crate::sync::Server {
            url: "http://127.0.0.1:9".into(),
            token: "tok".into(),
        };

        // Missing restrictions on team launch must fail closed.
        let err = agent
            .launch(
                "p-team-rbac",
                Some(srv.clone()),
                Some("lock-1".into()),
                Some(profile.clone()),
                None,
                None,
                false,
                false,
                false,
            )
            .await
            .expect_err("team launch without restrictions must be rejected");
        assert_eq!(
            err.downcast_ref::<super::Coded>().map(|c| c.code),
            Some("err.restrictionsMissing"),
            "{err:#}"
        );

        // Operator restrictions must refuse CDP launch before touching lock/bundle/proxy.
        let op = fury_shared::rbac::LaunchRestrictions::for_perms(
            fury_shared::rbac::PermSet::operator(),
        );
        let err_cdp = agent
            .launch(
                "p-team-rbac",
                Some(srv),
                Some("lock-1".into()),
                Some(profile),
                None,
                Some(op),
                true,
                false,
                false,
            )
            .await
            .expect_err("team operator launch with cdp=true must be rejected");
        assert_eq!(
            err_cdp.downcast_ref::<super::Coded>().map(|c| c.code),
            Some("err.cdpDenied"),
            "{err_cdp:#}"
        );

        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn team_stop_enforces_wipe_on_exit_on_push_success_and_keeps_recovery_on_failure() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-team-wipe-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        unsafe { std::env::set_var("FURY_HOME", &home) };
        let agent = super::Agent::new().await.expect("scratch agent");
        let team_key = [0x42u8; 32];

        // Case 1: Operator (`wipe_on_exit: true`), push succeeds -> profile_dir and `.version` wiped.
        let pid_wipe = "p-team-wipe-ok";
        let dir_wipe = crate::paths::profile_dir(pid_wipe);
        std::fs::create_dir_all(&dir_wipe).unwrap();
        std::fs::write(dir_wipe.join("Cookies"), b"session-data").unwrap();
        let (url_ok, push_ok, unlock_ok, srv_ok) = mock_team_server(200, 7).await;
        agent.running.lock().await.insert(
            pid_wipe.into(),
            super::Running {
                child: dummy_child(),
                profile_id: pid_wipe.into(),
                server: Some((crate::sync::Server { url: url_ok, token: "t".into() }, 6)),
                profile_key: Some(team_key),
                key_generation: Some(1),
                lock_token: Some("lk-1".into()),
                heartbeat: None,
                relay_port: 0,
                ws_endpoint: None,
                background: false,
                via_gateway: false,
                restrictions: fury_shared::rbac::LaunchRestrictions::for_perms(
                    fury_shared::rbac::PermSet::operator(),
                ),
                relay: crate::relay::RelayHandle::dummy_for_test(),
                wfp: std::sync::Arc::clone(&agent.wfp),
                wfp_enforced: false,
                runtime_tmp: None,
            },
        );
        let res_ok = agent.stop(pid_wipe).await.unwrap();
        assert_eq!(res_ok["wiped"], true, "{res_ok}");
        assert_eq!(res_ok["uploaded_version"], 7, "{res_ok}");
        assert!(!dir_wipe.exists(), "profile_dir should be wiped when wipe_on_exit=true");
        assert_eq!(crate::unsynced::held(pid_wipe), None);
        assert_eq!(crate::unsynced::base(pid_wipe), None);
        assert_eq!(push_ok.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(unlock_ok.load(std::sync::atomic::Ordering::SeqCst), 1);
        srv_ok.abort();

        // Case 2: Operator (`wipe_on_exit: true`), push fails -> local recovery copy & unsynced marker kept!
        let pid_fail = "p-team-wipe-fail";
        let dir_fail = crate::paths::profile_dir(pid_fail);
        std::fs::create_dir_all(&dir_fail).unwrap();
        std::fs::write(dir_fail.join("Cookies"), b"unsent-session").unwrap();
        let (url_fail, push_fail, unlock_fail, srv_fail) = mock_team_server(500, 0).await;
        agent.running.lock().await.insert(
            pid_fail.into(),
            super::Running {
                child: dummy_child(),
                profile_id: pid_fail.into(),
                server: Some((crate::sync::Server { url: url_fail, token: "t".into() }, 4)),
                profile_key: Some(team_key),
                key_generation: Some(1),
                lock_token: Some("lk-2".into()),
                heartbeat: None,
                relay_port: 0,
                ws_endpoint: None,
                background: false,
                via_gateway: false,
                restrictions: fury_shared::rbac::LaunchRestrictions::for_perms(
                    fury_shared::rbac::PermSet::operator(),
                ),
                relay: crate::relay::RelayHandle::dummy_for_test(),
                wfp: std::sync::Arc::clone(&agent.wfp),
                wfp_enforced: false,
                runtime_tmp: None,
            },
        );
        assert!(agent.stop(pid_fail).await.is_err());
        assert!(dir_fail.exists(), "recovery profile_dir must survive push failure");
        assert_eq!(crate::unsynced::base(pid_fail), Some(4));
        assert_eq!(push_fail.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(unlock_fail.load(std::sync::atomic::Ordering::SeqCst), 1);
        srv_fail.abort();

        // Case 3: Export-allowed member (`wipe_on_exit: false`), push succeeds -> local dir & `.version` kept.
        let pid_keep = "p-team-keep";
        let dir_keep = crate::paths::profile_dir(pid_keep);
        std::fs::create_dir_all(&dir_keep).unwrap();
        std::fs::write(dir_keep.join("Cookies"), b"kept-session").unwrap();
        let (url_keep, _, _, srv_keep) = mock_team_server(200, 9).await;
        agent.running.lock().await.insert(
            pid_keep.into(),
            super::Running {
                child: dummy_child(),
                profile_id: pid_keep.into(),
                server: Some((crate::sync::Server { url: url_keep, token: "t".into() }, 8)),
                profile_key: Some(team_key),
                key_generation: Some(1),
                lock_token: Some("lk-3".into()),
                heartbeat: None,
                relay_port: 0,
                ws_endpoint: None,
                background: false,
                via_gateway: false,
                restrictions: fury_shared::rbac::LaunchRestrictions::for_perms(
                    fury_shared::rbac::PermSet::full_profile_work(),
                ),
                relay: crate::relay::RelayHandle::dummy_for_test(),
                wfp: std::sync::Arc::clone(&agent.wfp),
                wfp_enforced: false,
                runtime_tmp: None,
            },
        );
        let res_keep = agent.stop(pid_keep).await.unwrap();
        assert_eq!(res_keep["wiped"], false, "{res_keep}");
        assert_eq!(res_keep["uploaded_version"], 9, "{res_keep}");
        assert!(dir_keep.exists(), "profile_dir should be kept when wipe_on_exit=false");
        assert_eq!(crate::unsynced::held(pid_keep), Some(9));
        srv_keep.abort();

        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn system_isolation_status_reports_portable_and_strict_modes() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-sys-iso-status-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        unsafe { std::env::set_var("FURY_HOME", &home) };
        let agent = super::Agent::new().await.expect("scratch agent");

        let st_default = agent.dispatch("settings.systemIsolationStatus", serde_json::json!({})).await.unwrap();
        assert_eq!(st_default["mode"], "portable");
        assert_eq!(st_default["strict_enabled"], false);
        assert_eq!(st_default["active_wfp_profiles"], 0);

        let updated = crate::client_net::ClientNetworkSettings {
            strict_system_isolation: true,
            ..Default::default()
        };
        crate::client_net::save(&updated).unwrap();
        let st_strict = agent.dispatch("settings.systemIsolationStatus", serde_json::json!({})).await.unwrap();
        assert_eq!(st_strict["mode"], "strict_wfp");
        assert_eq!(st_strict["strict_enabled"], true);

        let _ = crate::client_net::save(&crate::client_net::ClientNetworkSettings::default());
        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn strict_wfp_mode_refuses_launch_fail_closed_when_unprivileged() {
        if fury_platform::wfp::probe_availability().bfe_accessible {
            // Elevated test runner can legitimately initialize WFP; this test pins non-admin fail-closed refusal.
            return;
        }
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("fury-wfp-failclosed-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        let exe = std::env::current_exe().unwrap();
        unsafe {
            std::env::set_var("FURY_HOME", &home);
            std::env::set_var("FURY_CORE", &exe);
        }
        let agent = super::Agent::new().await.expect("scratch agent");
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);
        let persona = crate::personas::all().into_iter().next().expect("persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-strict-wfp",
            "project_id": null,
            "name": "strict-wfp",
            "notes": "",
            "tags": [],
            "persona_id": persona,
            "fp_seed": 1,
            "proxy_id": "px",
            "proxy": {
                "id": "px",
                "name": "px",
                "kind": "socks5",
                "host": "127.0.0.1",
                "port": dead_port,
                "username": null,
                "password": null,
                "last_country": "US",
                "last_ip": "1.2.3.4",
                "last_timezone": "America/New_York",
                "last_location": "37.77,-122.41",
                "rotate_url": null,
                "checker_url": format!("http://127.0.0.1:{dead_port}/ip")
            },
            "allow_no_proxy": true,
            "timezone": "America/New_York",
            "languages": ["en-US"],
            "overrides": {
                "launch": { "strict_system_isolation": true }
            },
            "start_urls": [],
            "last_opened_at": null
        }))
        .unwrap();

        let err = agent
            .launch("p-strict-wfp", None, None, Some(profile), None, None, false, false, true)
            .await
            .expect_err("strict WFP without privileges must refuse launch fail-closed");
        assert_eq!(
            err.downcast_ref::<super::Coded>().map(|c| c.code),
            Some("err.wfpRequired"),
            "{err:#}"
        );

        unsafe { std::env::remove_var("FURY_CORE") };
        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    async fn allow_no_proxy_follows_software_custom_proxy_fail_closed() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!(
            "fury-allow-no-proxy-sw-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::remove_dir_all(&home).ok();
        let exe = std::env::current_exe().unwrap();
        let prev_home = std::env::var_os("FURY_HOME");
        let prev_core = std::env::var_os("FURY_CORE");
        unsafe {
            std::env::set_var("FURY_HOME", &home);
            std::env::set_var("FURY_CORE", &exe);
        }

        let agent = super::Agent::new().await.expect("agent in scratch home");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = listener.local_addr().unwrap().port();
        drop(listener);

        crate::client_net::save(&crate::client_net::ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "socks5".into(),
            custom_proxy_host: "127.0.0.1".into(),
            custom_proxy_port: dead_port,
            ..Default::default()
        })
        .unwrap();

        let persona = crate::personas::all().into_iter().next().expect("persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-sw-custom-dead",
            "project_id": null,
            "name": "sw-custom-dead",
            "notes": "",
            "tags": [],
            "persona_id": persona,
            "fp_seed": 1,
            "proxy_id": null,
            "proxy": null,
            "allow_no_proxy": true,
            "timezone": null,
            "languages": null,
            "start_urls": [],
            "last_opened_at": null
        }))
        .unwrap();
        let pid = agent.store.upsert_profile(&profile).await.unwrap();

        let err = agent
            .launch(
                &pid,
                None,
                None,
                None,
                None,
                None,
                false,
                false,
                false,
            )
            .await
            .expect_err("dead software custom proxy must refuse launch fail-closed");
        let msg = format!("{err:#}");
        assert!(msg.contains("软件网络代理出口检测失败") || msg.contains("Fail-Closed"), "{msg}");

        unsafe {
            match prev_home {
                Some(v) => std::env::set_var("FURY_HOME", v),
                None => std::env::remove_var("FURY_HOME"),
            }
            match prev_core {
                Some(v) => std::env::set_var("FURY_CORE", v),
                None => std::env::remove_var("FURY_CORE"),
            }
        }
        std::fs::remove_dir_all(&home).ok();
    }

    #[tokio::test]
    async fn allow_no_proxy_rejects_unconfigured_software_custom_proxy() {
        let _guard = crate::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!(
            "fury-allow-no-proxy-bad-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::remove_dir_all(&home).ok();
        let exe = std::env::current_exe().unwrap();
        let prev_home = std::env::var_os("FURY_HOME");
        let prev_core = std::env::var_os("FURY_CORE");
        unsafe {
            std::env::set_var("FURY_HOME", &home);
            std::env::set_var("FURY_CORE", &exe);
        }

        let agent = super::Agent::new().await.expect("agent in scratch home");
        let net_path = crate::paths::client_network_file();
        if let Some(parent) = net_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let incomplete = crate::client_net::ClientNetworkSettings {
            network_mode: "custom".into(),
            custom_proxy_kind: "http".into(),
            custom_proxy_host: String::new(),
            custom_proxy_port: 0,
            ..Default::default()
        };
        std::fs::write(&net_path, serde_json::to_string(&incomplete).unwrap()).unwrap();

        let persona = crate::personas::all().into_iter().next().expect("persona").id;
        let profile: super::Profile = serde_json::from_value(serde_json::json!({
            "id": "p-sw-custom-empty",
            "project_id": null,
            "name": "sw-custom-empty",
            "notes": "",
            "tags": [],
            "persona_id": persona,
            "fp_seed": 1,
            "proxy_id": null,
            "proxy": null,
            "allow_no_proxy": true,
            "timezone": null,
            "languages": null,
            "start_urls": [],
            "last_opened_at": null
        }))
        .unwrap();
        let pid = agent.store.upsert_profile(&profile).await.unwrap();

        let err = agent
            .launch(
                &pid,
                None,
                None,
                None,
                None,
                None,
                false,
                false,
                false,
            )
            .await
            .expect_err("incomplete software custom proxy must refuse launch");
        let msg = format!("{err:#}");
        assert!(msg.contains("自定义代理") || msg.contains("尚未配置"), "{msg}");

        unsafe {
            match prev_home {
                Some(v) => std::env::set_var("FURY_HOME", v),
                None => std::env::remove_var("FURY_HOME"),
            }
            match prev_core {
                Some(v) => std::env::set_var("FURY_CORE", v),
                None => std::env::remove_var("FURY_CORE"),
            }
        }
        std::fs::remove_dir_all(&home).ok();
    }
}
