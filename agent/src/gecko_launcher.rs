// SPDX-License-Identifier: AGPL-3.0-or-later

//! Camoufox (Gecko / Firefox) process launcher.
//!
//! Translates Fury's validated `Persona`, `ProfileContext`, and local proxy
//! relay endpoint into Camoufox `CAMOU_CONFIG_*` environment variables and a
//! locked-down `firefox-profile/user.js` that routes 100% of browser traffic
//! through `127.0.0.1:<relay_port>` with remote DNS and stripped host proxy vars.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use fury_shared::persona::{Persona, ProfileContext};

const MAX_ENV_CHUNK_LEN: usize = 7000;

pub struct GeckoLaunchSpec<'a> {
    pub binary_path: &'a Path,
    pub profile_dir: &'a Path,
    pub runtime_tmp_dir: &'a Path,
    pub major_version: u32,
    pub persona: &'a Persona,
    pub context: &'a ProfileContext,
    pub relay_port: u16,
    pub start_urls: &'a [String],
    pub background: bool,
    pub overrides: &'a fury_shared::overrides::MachineOverrides,
    pub restrictions: fury_shared::rbac::LaunchRestrictions,
}

pub fn build_firefox_user_agent(os: &fury_shared::persona::PersonaOs, major: u32) -> String {
    match os.name.as_str() {
        "macOS" => format!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:{major}.0) Gecko/20100101 Firefox/{major}.0"
        ),
        _ => format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:{major}.0) Gecko/20100101 Firefox/{major}.0"
        ),
    }
}

pub fn build_camoufox_config(
    persona: &Persona,
    ctx: &ProfileContext,
    major: u32,
) -> serde_json::Value {
    let ua = build_firefox_user_agent(&persona.os, major);
    let mut map = serde_json::Map::new();

    map.insert("navigator.userAgent".into(), serde_json::json!(ua));
    map.insert("navigator.appVersion".into(), serde_json::json!("5.0"));
    map.insert(
        "navigator.platform".into(),
        serde_json::json!(persona.os.platform),
    );
    map.insert(
        "navigator.hardwareConcurrency".into(),
        serde_json::json!(persona.cpu.cores),
    );
    map.insert(
        "navigator.maxTouchPoints".into(),
        serde_json::json!(persona.max_touch_points),
    );

    if let Some(primary_lang) = ctx.languages.first() {
        map.insert(
            "navigator.language".into(),
            serde_json::json!(primary_lang),
        );
    }
    if !ctx.languages.is_empty() {
        map.insert(
            "navigator.languages".into(),
            serde_json::json!(ctx.languages),
        );
    }

    map.insert("screen.width".into(), serde_json::json!(persona.screen.width));
    map.insert("screen.height".into(), serde_json::json!(persona.screen.height));
    map.insert(
        "screen.availWidth".into(),
        serde_json::json!(persona.screen.avail_width),
    );
    map.insert(
        "screen.availHeight".into(),
        serde_json::json!(persona.screen.avail_height),
    );
    map.insert(
        "screen.colorDepth".into(),
        serde_json::json!(persona.screen.color_depth),
    );
    map.insert(
        "screen.pixelDepth".into(),
        serde_json::json!(persona.screen.color_depth),
    );
    map.insert(
        "window.devicePixelRatio".into(),
        serde_json::json!(persona.screen.device_pixel_ratio),
    );

    map.insert("timezone".into(), serde_json::json!(ctx.timezone));
    if !ctx.ui_locale.is_empty() {
        map.insert("locale:language".into(), serde_json::json!(ctx.ui_locale));
    }
    if let Some((lat, lon)) = ctx.geolocation {
        map.insert("geolocation:latitude".into(), serde_json::json!(lat));
        map.insert("geolocation:longitude".into(), serde_json::json!(lon));
    }

    map.insert(
        "webGl:vendor".into(),
        serde_json::json!(persona.gpu.webgl_vendor),
    );
    map.insert(
        "webGl:renderer".into(),
        serde_json::json!(persona.gpu.webgl_renderer),
    );

    if !persona.fonts.is_empty() {
        map.insert("fonts".into(), serde_json::json!(persona.fonts));
    }
    map.insert("webrtc:ipv4".into(), serde_json::json!(""));
    map.insert("webrtc:ipv6".into(), serde_json::json!(""));

    serde_json::Value::Object(map)
}

fn json_to_ascii(v: &serde_json::Value) -> Result<String> {
    let raw = serde_json::to_string(v)?;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if (ch as u32) < 0x80 {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(out)
}

pub fn split_camou_env_chunks(config: &serde_json::Value) -> Result<BTreeMap<String, String>> {
    let ascii = json_to_ascii(config)?;
    let mut chunks = BTreeMap::new();
    let bytes = ascii.as_bytes();
    let mut idx = 1usize;
    let mut offset = 0usize;
    while offset < bytes.len() {
        let end = (offset + MAX_ENV_CHUNK_LEN).min(bytes.len());
        let slice = std::str::from_utf8(&bytes[offset..end])?;
        chunks.insert(format!("CAMOU_CONFIG_{idx}"), slice.to_string());
        offset = end;
        idx += 1;
    }
    Ok(chunks)
}

pub fn build_user_js(
    relay_port: u16,
    overrides: &fury_shared::overrides::MachineOverrides,
    restrictions: &fury_shared::rbac::LaunchRestrictions,
) -> String {
    use fury_shared::overrides::{PermissionMode, WebRtcPolicy};
    let launch = overrides.launch.as_ref();
    let peer_conn = match overrides.webrtc {
        Some(WebRtcPolicy::Default | WebRtcPolicy::DefaultPublicInterfaceOnly) => "true",
        _ => "false",
    };
    let geo_pref = match overrides.geo_permission {
        Some(PermissionMode::Denied) => r#"user_pref("geo.enabled", false);"#,
        _ => r#"user_pref("geo.enabled", true);"#,
    };
    let notif_pref = match overrides.notifications_permission {
        Some(PermissionMode::Denied) => r#"user_pref("dom.webnotifications.enabled", false);"#,
        _ => r#"user_pref("dom.webnotifications.enabled", true);"#,
    };
    let img_pref = if launch.and_then(|l| l.disable_images) == Some(true) {
        r#"user_pref("permissions.default.image", 2);"#
    } else {
        r#"user_pref("permissions.default.image", 1);"#
    };
    let dnt_pref = if launch.and_then(|l| l.do_not_track) == Some(true) {
        r#"user_pref("privacy.donottrackheader.enabled", true);"#
    } else {
        r#"user_pref("privacy.donottrackheader.enabled", false);"#
    };
    let pwd_pref = if restrictions.lock_data_export
        || launch.and_then(|l| l.disable_save_password) == Some(true)
    {
        r#"user_pref("signon.rememberSignons", false);"#
    } else {
        r#"user_pref("signon.rememberSignons", true);"#
    };
    let restore_pref = if launch.and_then(|l| l.restore_last_session) == Some(false) {
        r#"user_pref("browser.startup.page", 1);"#
    } else {
        r#"user_pref("browser.startup.page", 3);"#
    };
    let mute_pref = if launch.and_then(|l| l.mute_audio) == Some(true) {
        r#"user_pref("media.volume_scale", "0.0");"#
    } else {
        ""
    };
    let devtools_prefs = if restrictions.lock_devtools {
        concat!(
            "user_pref(\"devtools.policy.disabled\", true);\n",
            "user_pref(\"devtools.chrome.enabled\", false);\n",
            "user_pref(\"devtools.debugger.remote-enabled\", false);\n",
            "user_pref(\"devtools.debugger.prompt-connection\", false);\n",
            "user_pref(\"devtools.inspector.enabled\", false);\n",
            "user_pref(\"devtools.webconsole.enabled\", false);\n",
            "user_pref(\"devtools.netmonitor.enabled\", false);\n",
            "user_pref(\"devtools.storage.enabled\", false);"
        )
    } else {
        "user_pref(\"devtools.policy.disabled\", false);"
    };
    let export_prefs = if restrictions.lock_data_export {
        concat!(
            "user_pref(\"signon.management.page.fileImport.enabled\", false);\n",
            "user_pref(\"browser.bookmarks.autoExportHTML\", false);\n",
            "user_pref(\"identity.fxaccounts.enabled\", false);\n",
            "user_pref(\"services.sync.enabled\", false);\n",
            "user_pref(\"extensions.getAddons.showPane\", false);\n",
            "user_pref(\"xpinstall.enabled\", false);"
        )
    } else {
        ""
    };
    format!(
        r#"// Managed by Fury Gecko Launcher (Fail-Closed proxy routing)
user_pref("network.proxy.type", 1);
user_pref("network.proxy.http", "127.0.0.1");
user_pref("network.proxy.http_port", {relay_port});
user_pref("network.proxy.ssl", "127.0.0.1");
user_pref("network.proxy.ssl_port", {relay_port});
user_pref("network.proxy.no_proxies_on", "");
user_pref("network.proxy.allow_hijacking_localhost", true);
user_pref("network.proxy.socks_remote_dns", true);
user_pref("network.proxy.failover_direct", false);
user_pref("network.proxy.failover_timeout", 0);
user_pref("network.proxy.share_proxy_settings", true);
user_pref("network.proxy.socks", "");
user_pref("network.proxy.socks_port", 0);
user_pref("network.http.http3.enable", false);
user_pref("network.trr.mode", 5);
user_pref("network.dns.disablePrefetch", true);
user_pref("network.prefetch-next", false);
user_pref("media.peerconnection.enabled", {peer_conn});
user_pref("media.peerconnection.ice.proxy_only_if_behind_proxy", true);
user_pref("media.peerconnection.ice.default_address_only", true);
user_pref("media.peerconnection.ice.no_host", true);
{geo_pref}
{notif_pref}
{img_pref}
{dnt_pref}
{pwd_pref}
{restore_pref}
{mute_pref}
{devtools_prefs}
{export_prefs}
user_pref("app.update.enabled", false);
user_pref("app.update.auto", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.tabs.warnOnClose", false);
"#
    )
}

pub(crate) fn build_gecko_args(
    ff_profile_dir: &Path,
    overrides: &fury_shared::overrides::MachineOverrides,
    start_urls: &[String],
) -> Result<Vec<String>> {
    let mut args = vec![
        "-profile".to_string(),
        ff_profile_dir.to_string_lossy().to_string(),
        "-no-remote".to_string(),
        // Allow switching cleanly between Camoufox 159/158/156/152 on the same profile.
        "-allow-downgrade".to_string(),
    ];
    #[cfg(windows)]
    {
        // Keep the Windows launcher process attached until the real browser exits so
        // Agent's reaper and Job Object do not mistake launcher handoff for exit.
        args.push("-wait-for-browser".to_string());
    }
    if let Some(launch) = &overrides.launch {
        if launch.headless == Some(true) {
            args.push("-headless".to_string());
        }
        if launch.window_mode == Some(fury_shared::overrides::WindowMode::Custom) {
            if let Some(w) = launch.window_width {
                args.push("-width".to_string());
                args.push(w.to_string());
            }
            if let Some(h) = launch.window_height {
                args.push("-height".to_string());
                args.push(h.to_string());
            }
        }
    }

    for url in start_urls {
        if url.trim().is_empty() {
            continue;
        }
        args.push(crate::launcher::validate_http_start_url(url)?);
    }
    Ok(args)
}

pub fn spawn(spec: &GeckoLaunchSpec<'_>) -> Result<fury_platform::ManagedChild> {
    let ff_profile_dir = spec.profile_dir.join("firefox-profile");
    let tmp_dir = spec.runtime_tmp_dir;
    std::fs::create_dir_all(&ff_profile_dir)?;
    std::fs::create_dir_all(tmp_dir)?;
    if crate::paths::is_reparse_or_symlink(&std::fs::symlink_metadata(tmp_dir)?) {
        anyhow::bail!("runtime temp dir must not be a symlink or reparse point: {}", tmp_dir.display());
    }

    if let Some(launch) = &spec.overrides.launch {
        if launch.delete_cache_before_launch == Some(true) {
            let _ = std::fs::remove_dir_all(ff_profile_dir.join("cache2"));
        }
        if launch.delete_cookies_before_launch == Some(true) {
            let _ = std::fs::remove_file(ff_profile_dir.join("cookies.sqlite"));
            let _ = std::fs::remove_file(ff_profile_dir.join("cookies.sqlite-wal"));
        }
    }

    let user_js_path = ff_profile_dir.join("user.js");
    std::fs::write(
        &user_js_path,
        build_user_js(spec.relay_port, spec.overrides, &spec.restrictions),
    )?;

    let cfg = build_camoufox_config(spec.persona, spec.context, spec.major_version);
    let camou_env = split_camou_env_chunks(&cfg)?;
    let args = build_gecko_args(&ff_profile_dir, spec.overrides, spec.start_urls)?;

    let tmp_str = tmp_dir.to_string_lossy().to_string();
    let mut env_set = vec![
        ("TEMP".to_string(), tmp_str.clone()),
        ("TMP".to_string(), tmp_str),
        ("MOZ_ALLOW_DOWNGRADE".to_string(), "1".to_string()),
    ];
    for (k, v) in camou_env {
        env_set.push((k, v));
    }
    let mut env_remove = crate::launcher::PROXY_ENV_VARS.to_vec();
    env_remove.push("MOZ_LAUNCHER_PROCESS");

    let child = fury_platform::spawn_unprivileged(&fury_platform::SpawnOptions {
        program: spec.binary_path,
        args: &args,
        env_remove: &env_remove,
        env_set: &env_set,
        inherit_handles: &[],
        create_no_window: false,
        force_restricted_token: false,
    })?;
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_ascii_config_chunks_and_formats_firefox_ua() {
        let persona: Persona = serde_json::from_str(include_str!(
            "../../shared/personas/windows-11-rtx4060-1920x1080.json"
        ))
        .unwrap();
        let ctx = ProfileContext {
            timezone: "America/New_York".into(),
            languages: vec!["en-US".into(), "en".into()],
            ui_locale: "en-US".into(),
            geolocation: Some((40.71, -74.0)),
            chrome_major: 158,
            chrome_full_version: "158.0.8127.89".into(),
        };

        let cfg = build_camoufox_config(&persona, &ctx, 159);
        assert!(cfg["navigator.userAgent"]
            .as_str()
            .unwrap()
            .contains("Firefox/159.0"));
        assert_eq!(cfg["timezone"], "America/New_York");

        let chunks = split_camou_env_chunks(&cfg).unwrap();
        assert!(!chunks.is_empty());
        let joined: String = (1..=chunks.len())
            .map(|i| chunks[&format!("CAMOU_CONFIG_{i}")].as_str())
            .collect();
        let parsed: serde_json::Value = serde_json::from_str(&joined).unwrap();
        assert_eq!(parsed["screen.width"], persona.screen.width);

        let unrestricted = fury_shared::rbac::LaunchRestrictions::for_perms(
            fury_shared::rbac::PermSet::full_profile_work(),
        );
        let js = build_user_js(
            43210,
            &fury_shared::overrides::MachineOverrides::default(),
            &unrestricted,
        );
        assert!(js.contains("network.proxy.http_port\", 43210"));
        assert!(js.contains("network.proxy.no_proxies_on\", \"\""));
        assert!(js.contains("network.proxy.allow_hijacking_localhost\", true"));
        assert!(js.contains("network.proxy.failover_direct\", false"));
        assert!(js.contains("network.http.http3.enable\", false"));
        assert!(!js.contains("network.http.http3.enabled\""));
        assert!(js.contains("network.trr.mode\", 5"));
        assert!(js.contains("media.peerconnection.ice.no_host\", true"));
        assert!(js.contains("devtools.policy.disabled\", false"));
        assert!(js.contains("signon.rememberSignons\", true"));

        let operator = fury_shared::rbac::LaunchRestrictions::for_perms(
            fury_shared::rbac::PermSet::operator(),
        );
        let locked_js = build_user_js(
            43210,
            &fury_shared::overrides::MachineOverrides::default(),
            &operator,
        );
        assert!(locked_js.contains("devtools.policy.disabled\", true"));
        assert!(locked_js.contains("devtools.debugger.remote-enabled\", false"));
        assert!(locked_js.contains("signon.rememberSignons\", false"));
        assert!(locked_js.contains("identity.fxaccounts.enabled\", false"));
        assert!(locked_js.contains("xpinstall.enabled\", false"));

        assert!(crate::launcher::validate_http_start_url("https://example.com").is_ok());
        assert!(crate::launcher::validate_http_start_url("--no-proxy-server").is_err());
        assert!(crate::launcher::validate_http_start_url("file:///etc/passwd").is_err());

        let args = build_gecko_args(
            Path::new("C:/tmp/ff-profile"),
            &fury_shared::overrides::MachineOverrides::default(),
            &["http://fury.invalid/abc/".to_string()],
        )
        .unwrap();
        assert!(args.contains(&"-profile".to_string()));
        assert!(args.contains(&"-no-remote".to_string()));
        assert!(args.contains(&"-allow-downgrade".to_string()));
        #[cfg(windows)]
        assert!(args.contains(&"-wait-for-browser".to_string()));
        assert!(!args.contains(&"--".to_string()));
        assert!(args.ends_with(&["http://fury.invalid/abc/".to_string()]));
    }
}
