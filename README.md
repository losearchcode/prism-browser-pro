# Prism Browser Pro

[简体中文](README.zh-CN.md)

Windows-focused anti-detect browser built on top of [Fury Anti-Detect Browser](https://github.com/furyteamtop/fury-antidetect-browser) (currently synced to upstream `v0.7.5`), extended with an embedded `sing-box` isolation gateway, multi-engine kernel management (Chromium + Camoufox), pre-launch environment anomaly locking, and portable in-place updates.

Works standalone with no account or server required. Optional self-hosted team sync and built-in MCP automation are inherited from Fury.

## What's added over upstream Fury

- **Embedded `sing-box` isolation gateway** (`services/net-gateway`):
  - Parses Clash YAML, Base64, Sing-box JSON, and plain URI lists (`vless`, `vmess`, `trojan`, `hysteria2`, `tuic`, `ss`, `socks5`, `http`, `wireguard`).
  - Supports single-hop nodes and two-hop proxy chains (`detour` to static residential/landing proxies).
  - Assigns each running profile its own local authenticated SOCKS5 endpoint and Fail-Closed routing (drops traffic on node failure or exit drift rather than falling back to host IP).
  - Supports in-place subscription and node editing without breaking existing profile bindings, plus per-node and batch exit/UDP probing.
- **Multi-kernel manager (Chromium + Camoufox)**:
  - Manage Fury Chromium and Camoufox (Gecko/Firefox) builds from one panel, with per-profile kernel selection.
  - Downloads are SHA-256 verified and stored inside the project/portable `kernels/` directory instead of `%APPDATA%`.
- **Pre-launch anomaly lock**:
  - Records exit IP, country, proxy binding, kernel ID, and core fingerprint summary on successful launch.
  - Automatically locks the profile before launch when key parameters drift from the last baseline, showing a field-by-field diff until you explicitly unlock it.
- **Client network & proxy settings**:
  - Configure how the desktop client itself connects (system proxy, direct, or custom HTTP/HTTPS/SOCKS5) without affecting per-profile isolation.
  - Separate diagnostics for direct local network vs. active proxy exit, configurable IP query channels, bypass whitelist, and optional `sing-box` gateway auto-start.
- **Extended profile & launch options**:
  - Per-profile WebRTC policies, AudioContext/ClientRects modes, media device counts, WebGPU/battery/permission overrides, window geometry, pre-launch cache/cookie cleanup, and optional direct (no-proxy) launches.
- **Portable in-place self-updater**:
  - Updates directly inside the portable folder from GitHub Releases (`latest-portable.json` + `.zip`) or a local `.zip` package, honoring client proxy settings, verifying SHA-256 (and optional `minisign` signatures), and rolling back automatically if file replacement fails.
  - Includes a read-only upstream Fury version check so upstream updates never silently overwrite custom builds.

## Architecture

```
desktop (Tauri / React) ──IPC──▶ fury-agent (Rust) ──spawn──▶ Chromium / Camoufox
                                        │
                                        ├── loopback relay (per-profile)
                                        └── HTTP RPC ──▶ mz-net-gateway (Go / sing-box)
```

- `desktop/` — Tauri 2 + React 19 desktop shell and UI.
- `agent/` — Local Rust daemon managing profiles, relays, kernels, launch guard, and the built-in MCP server (`fury-agent mcp`).
- `services/net-gateway/` — Go sidecar embedding `sing-box` for subscription parsing, node probing, per-profile routing, and drift guards.
- `shared-rs/` & `platform-rs/` — Shared fingerprint/persona models, validation, and OS primitives.

## Quick Start (Portable Release)

1. Download `prism-browser-pro-<version>-windows-x64-portable.zip` from [Releases](https://github.com/losearchcode/prism-browser-pro/releases).
2. Extract to any folder (e.g. `D:\prism-browser-pro`).
3. Run `fury-desktop.exe`.
4. Open **Kernel Manager** to install a Chromium or Camoufox kernel (stored in `<app_dir>\kernels`), configure a proxy or subscription in **Subscriptions / Gateway**, and launch a profile.

In-app updates can be triggered from **Settings -> About**. Releases use a 4-part version (`v<upstream-fury>.<rev>`, e.g. `v0.7.5.1`) so the first three segments always match the synced Fury baseline.

## Build from Source (Windows)

Prerequisites: Rust (stable MSVC), Go `1.25.5+`, Node.js `20+`.

```powershell
# Optional: keep Cargo / Go / pnpm caches inside the repo folder
. .\scripts\use-project-cache.ps1

# 1. Build embedded sing-box gateway
Push-Location services\net-gateway
$env:CGO_ENABLED = "0"
go build -tags "with_quic,with_utls,with_wireguard" -ldflags="-s -w" -o bin\mz-net-gateway.exe .\cmd\gateway
Pop-Location

# 2. Build local agent (Release)
cargo build --release -p fury-agent

# 3. Build standalone desktop executable (embeds frontend assets)
Push-Location desktop
npm ci
npx tauri build --no-bundle
Pop-Location
```

Outputs are placed in `target\release\` (`fury-desktop.exe`, `fury-agent.exe`, plus `services\net-gateway\bin\mz-net-gateway.exe`).

To package a portable release zip and `latest-portable.json` locally:

```powershell
.\scripts\build-portable-release.ps1 -Version "0.7.5.1" -Repo "losearchcode/prism-browser-pro"
```

## Testing

```powershell
. .\scripts\use-project-cache.ps1
cargo test -p fury-shared
cargo test -p fury-agent
cargo test -p fury-desktop
```

## Syncing Upstream Fury

The synced upstream tag is tracked in `.upstream-fury-rev`. To inspect or export filtered patches when upstream releases a new version:

```powershell
.\scripts\sync-upstream-fury.ps1
.\scripts\sync-upstream-fury.ps1 -ExportPatch
```

## Credits & License

- Built on [furyteamtop/fury-antidetect-browser](https://github.com/furyteamtop/fury-antidetect-browser) (`AGPL-3.0-or-later`).
- Embedded proxy core powered by [sagernet/sing-box](https://github.com/SagerNet/sing-box).
- Gecko kernel support targets [Camoufox](https://github.com/daijro/camoufox).

Licensed under the **GNU Affero General Public License v3.0 or later** ([LICENSE](LICENSE)).
