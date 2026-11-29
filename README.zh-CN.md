# Prism Browser Pro

[English](README.md)

基于 [Fury Anti-Detect Browser](https://github.com/furyteamtop/fury-antidetect-browser)（当前已同步至上游 `v0.7.5`）二次开发的 Windows 指纹浏览器，补充了嵌入式 `sing-box` 隔离网关、多内核管理（Chromium + Camoufox）、启动前环境异常锁、客户端级代理控制以及绿色便携版原地更新。

默认单机本地运行，无需账号与远端服务器；同时保留了上游 Fury 的 C++ 级 Chromium 指纹伪装、内置 MCP 自动化服务、插件管理、养号预热与窗口同步能力。

## 相对上游 Fury 的主要扩展

- **嵌入式 `sing-box` 隔离网关（`services/net-gateway`）**：
  - 支持 Clash YAML、Base64、Sing-box JSON 与明文 URI 订阅解析（`vless` / `vmess` / `trojan` / `hysteria2` / `tuic` / `ss` / `socks5` / `http` / `wireguard`）。
  - 支持单跳节点直连与链式双跳代理（机场前跳 `detour` 至静态住宅/落地节点）。
  - 每个运行中的环境分配独立本地鉴权 SOCKS5 端口并启用 Fail-Closed 阻断策略（节点掉线或出口漂移时直接阻断，不回退本机真实 IP）。
  - 支持订阅源与已有节点就地编辑（保留原节点 ID，不破坏已绑定的环境），并提供单节点与批量真连接/UDP 体检。
- **多内核中心（Chromium + Camoufox）**：
  - 同一界面管理 Fury Chromium 与 Camoufox（Firefox/Gecko）双引擎，可按窗口自由切换内核。
  - 内核下载经 SHA-256 校验，默认存放在项目/便携目录下的 `kernels/` 文件夹，不占用 C 盘 `%APPDATA%`。
- **启动前环境异常锁**：
  - 每次正常启动自动记录出口 IP、国家、代理绑定、内核 ID 与核心指纹摘要作为基线。
  - 下次启动若检测到关键参数异常变化，自动拦截并锁定窗口，逐项展示基线与当前值差异，由使用者明确确认后再解锁。
- **客户端自身网络与代理设置**：
  - 可独立配置桌面端自身的联网方式（系统代理 / 直接连接 / 自定义 HTTP·HTTPS·SOCKS5），与各浏览器窗口的隔离代理互不干扰。
  - 区分「检测本地网络（强制直连）」与「检测代理网络（系统/自定义代理）」，支持默认 IP 查询渠道、白名单及 `sing-box` 网关开机自启开关。
- **扩展指纹与启动行为参数**：
  - 补充 WebRTC 策略、AudioContext / ClientRects 模式、媒体设备数量、WebGPU / 电池 / 权限覆盖、窗口尺寸与位置、启动前清理缓存/Cookie 及按需无代理直连启动。
- **绿色便携版原地自更新**：
  - 支持从自己的 GitHub Release（`latest-portable.json` + `.zip`）或本地 `.zip` 包直接原地校验、备份替换并重启，走客户端代理下载、强制 SHA-256（及可选 `minisign`）校验，失败自动回滚。
  - 「设置 → 关于」提供只读的上游 Fury 版本追踪提示，避免误点将定制版覆盖回原版。

## 整体结构

```
desktop (Tauri / React) ──IPC──▶ fury-agent (Rust) ──启动──▶ Chromium / Camoufox
                                        │
                                        ├── 独立本地回环中继（每环境隔离）
                                        └── HTTP RPC ──▶ mz-net-gateway (Go / sing-box)
```

- `desktop/`：Tauri 2 + React 19 桌面端外壳与界面。
- `agent/`：本地 Rust 后台守护进程，负责环境管理、代理中继、多内核管理、异常锁与内置 MCP 服务（`fury-agent mcp`）。
- `services/net-gateway/`：嵌入 `sing-box` 的 Go 网关进程，负责订阅解析、节点体检、按环境独立路由与漂移熔断。
- `shared-rs/` 与 `platform-rs/`：共享指纹/机型配置模型、参数校验与操作系统底层封装。

## 快速使用（绿色便携版）

1. 在 [Releases](https://github.com/losearchcode/prism-browser-pro/releases) 下载 `prism-browser-pro-<version>-windows-x64-portable.zip`。
2. 解压到任意目录（例如 `D:\prism-browser-pro`）。
3. 运行 `fury-desktop.exe`。
4. 在 **多内核中心** 安装 Chromium 或 Camoufox 内核（自动存入当前目录 `kernels/`），在 **订阅池 / 网关** 或 **代理** 中配好出口即可创建并启动环境。

后续版本可在软件内 **设置 → 关于** 直接点击检查并原地更新。版本号采用四段式（`v<Fury版本>.<自研修订>`，例如 `v0.7.5.1`），前三位与已同步的上游 Fury 基线保持一致。

## 本地从源码构建（Windows）

环境要求：Rust（stable MSVC）、Go `1.25.5+`、Node.js `20+`。

```powershell
# 可选：将 Cargo / Go / pnpm 缓存限制在项目 .cache/ 目录内
. .\scripts\use-project-cache.ps1

# 1. 编译嵌入式 sing-box 网关
Push-Location services\net-gateway
$env:CGO_ENABLED = "0"
go build -tags "with_quic,with_utls,with_wireguard" -ldflags="-s -w" -o bin\mz-net-gateway.exe .\cmd\gateway
Pop-Location

# 2. 编译本地 agent（Release）
cargo build --release -p fury-agent

# 3. 编译内嵌前端资源的独立桌面端程序
Push-Location desktop
npm ci
npx tauri build --no-bundle
Pop-Location
```

构建产物位于 `target\release\`（`fury-desktop.exe`、`fury-agent.exe`）及 `services\net-gateway\bin\mz-net-gateway.exe`。

如需一键打包本地便携更新包与清单文件：

```powershell
.\scripts\build-portable-release.ps1 -Version "0.7.5.1" -Repo "losearchcode/prism-browser-pro"
```

## 运行测试

```powershell
. .\scripts\use-project-cache.ps1
cargo test -p fury-shared
cargo test -p fury-agent
cargo test -p fury-desktop
```

## 跟进上游 Fury 更新

已同步的上游基线记录在 `.upstream-fury-rev`。当上游 Fury 发布新版本时，可查看变更或导出过滤后的补丁：

```powershell
.\scripts\sync-upstream-fury.ps1
.\scripts\sync-upstream-fury.ps1 -ExportPatch
```

## 致谢与开源协议

- 底层基于 [furyteamtop/fury-antidetect-browser](https://github.com/furyteamtop/fury-antidetect-browser)（`AGPL-3.0-or-later`）。
- 嵌入式代理核心基于 [sagernet/sing-box](https://github.com/SagerNet/sing-box)。
- Gecko 引擎支持适配 [Camoufox](https://github.com/daijro/camoufox)。

本项目遵循 **GNU Affero General Public License v3.0 or later** 协议发布，详见 [LICENSE](LICENSE)。
