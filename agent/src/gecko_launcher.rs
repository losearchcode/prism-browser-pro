// SPDX-License-Identifier: AGPL-3.0-or-later

//! Camoufox (Gecko / Firefox) process launcher.
//!
//! Translates Fury's validated `Persona`, `ProfileContext`, and local proxy
//! relay endpoint into Camoufox `CAMOU_CONFIG_*` environment variables and a
//! locked-down `firefox-profile/user.js` that routes 100% of browser traffic
//! through `127.0.0.1:<relay_port>` with remote DNS and stripped host proxy vars.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::Result;
use fury_shared::persona::{Persona, ProfileContext};

const MAX_ENV_CHUNK_LEN: usize = 7000;

pub struct GeckoLaunchSpec<'a> {
    pub binary_path: &'a Path,
    pub profile_dir: &'a Path,
    pub major_version: u32,
    pub persona: &'a Persona,
    pub context: &'a ProfileContext,
    pub relay_port: u16,
    pub start_urls: &'a [String],
    pub background: bool,
    pub overrides: &'a fury_shared::overrides::MachineOverrides,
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
    let pwd_pref = if launch.and_then(|l| l.disable_save_password) == Some(true) {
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
    format!(
        r#"// Managed by Fury Gecko Launcher (Fail-Closed proxy routing)
user_pref("network.proxy.type", 1);
user_pref("network.proxy.http", "127.0.0.1");
user_pref("network.proxy.http_port", {relay_port});
user_pref("network.proxy.ssl", "127.0.0.1");
user_pref("network.proxy.ssl_port", {relay_port});
user_pref("network.proxy.no_proxies_on", "");
user_pref("network.proxy.socks_remote_dns", true);
user_pref("media.peerconnection.enabled", {peer_conn});
user_pref("media.peerconnection.ice.proxy_only_if_behind_proxy", true);
{geo_pref}
{notif_pref}
{img_pref}
{dnt_pref}
{pwd_pref}
{restore_pref}
{mute_pref}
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

pub fn spawn(spec: &GeckoLaunchSpec<'_>) -> Result<Child> {
    let ff_profile_dir = spec.profile_dir.join("firefox-profile");
    let tmp_dir = spec.profile_dir.join("tmp");
    std::fs::create_dir_all(&ff_profile_dir)?;
    std::fs::create_dir_all(&tmp_dir)?;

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
    std::fs::write(&user_js_path, build_user_js(spec.relay_port, spec.overrides))?;

    let cfg = build_camoufox_config(spec.persona, spec.context, spec.major_version);
    let camou_env = split_camou_env_chunks(&cfg)?;

    let mut cmd = Command::new(spec.binary_path);
    cmd.arg("-profile")
        .arg(&ff_profile_dir)
        .arg("-no-remote");
    if let Some(launch) = &spec.overrides.launch {
        if launch.headless == Some(true) {
            cmd.arg("-headless");
        }
        if launch.window_mode == Some(fury_shared::overrides::WindowMode::Custom) {
            if let Some(w) = launch.window_width {
                cmd.arg("-width").arg(w.to_string());
            }
            if let Some(h) = launch.window_height {
                cmd.arg("-height").arg(h.to_string());
            }
        }
    }

    for url in spec.start_urls {
        let u = url.trim();
        if !u.is_empty() {
            cmd.arg(u);
        }
    }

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
    cmd.env("TEMP", &tmp_dir).env("TMP", &tmp_dir);

    for (k, v) in camou_env {
        cmd.env(k, v);
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if spec.background {
            cmd.creation_flags(CREATE_NO_WINDOW);
        } else {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
    }

    Ok(cmd.spawn()?)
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

        let js = build_user_js(43210, &fury_shared::overrides::MachineOverrides::default());
        assert!(js.contains("network.proxy.http_port\", 43210"));
        assert!(js.contains("network.proxy.no_proxies_on\", \"\""));
    }
}
