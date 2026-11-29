# 高仿真强隔离指纹浏览器 — 系统架构设计文档 (v2.0 自用/团队内部终稿)

> [!NOTE]
> 本文档面向**自用 / 团队内部使用**场景，计划在独立新工作空间（推荐 `<project_root>` 等 NVMe 目录）中落地。由于不涉及对外闭源商业分发，**无需承担 AGPL-3.0 商业闭源冲突**，最终采用 **“基于 `mouzhai163/mz-browser`（Tauri 2 + React 19 + Rust 2024）开源底座二次开发 + 吸收 `RoxyBrowser (v4.0.9)` 工程经验”** 的高性价比路线：
> - **项目底座**：Fork `mouzhai163/mz-browser`（已自带双 C++ 内核、同源设备画像自洽、启动指纹生效确认、同步器、拟人 RPA 与分档本地 HTTP API）
> - **核心内核**：直接复用 `mouzhai163/browser-kernel` 的 **Chromium 155–157 + Camoufox Firefox 158** 预编译双内核与 `overlay/driver` 补丁体系（平时零编译跟进上游，需要专属补丁时季度云端按量编译）
> - **三大重点自研强化方向**：
>   1. **内置全功能节点订阅与嵌入式 `sing-box` 并发隔离网关**（多订阅源 3-Way Diff 防漂移 + 订阅跳板→静态住宅链式代理 + 每窗口独立 DNS + 毫秒级 IP 漂移 Fail-Closed 熔断）
>   2. **OS / 进程 / 隐性状态强隔离加固**（Windows Job Object 进程树回收与 16GB 内存限额 + `TEMP/ShaderCache` 隔离 + 本地端口扫描防探测 + 每 Profile 独立 DEK 加密）
>   3. **跨平台 Trait 边界整理与团队内部协同能力**（Windows 首发稳固，预留 macOS/Linux Trait，支持团队私有 S3/MinIO 加密同步）

---

## 1. 设计目标与核心原则

1. **真实环境模拟（Realistic Simulation）**
   - 摒弃“随机拼凑参数 + 粗暴随机加噪”，以**真实物理设备画像库（Device Persona）**为基线，结合**确定性种子派生（Deterministic PRNG）**与**跨维度一致性引擎**，保证同一环境重启稳定、多环境分布自然、全栈（网络/主线程/Worker/图形/字体/时区/语言）自洽。
   - 指纹伪装全部下沉至**定制浏览器内核 C++ 层**，规避纯 JS Hook 易被原型链检测、iframe 逃逸、Worker 穿帮的致命缺陷。
2. **全维度强隔离（Strong Isolation）**
   - 实现 **Profile ↔ Profile** 以及 **Profile ↔ 宿主机** 在**网络协议栈、显性/隐性存储、OS 进程与沙箱、临时文件与凭证**四个维度的零交叉污染。
   - 网络采用 **Fail-Closed（故障即熔断）** 原则：代理断开、节点下线或出口 IP/国家漂移时，绝不回退宿主机直连。
3. **内置多协议节点订阅与并发代理隔离（Built-in Subscription Gateway）**
   - 内嵌多协议代理核心，原生支持主流节点订阅导入、增量同步、真实落地 IP 体检，并支持 **“单窗口独占订阅节点”** 与 **“订阅中转 + 静态住宅落地（链式代理）”** 两种模式，窗口热插拔 0 中断。

---

## 2. 参考项目与路径映射索引

在新工作空间开发时，可对照以下本地参考实现与开源生态项目进行设计与验证。

### 2.1 本地参考项目：`d:\RoxyBrowser` (RoxyBrowser v4.0.9)

| 模块能力 | 本地参考路径 / 内部源码定位 | 借鉴点 | 本方案的改进 / 重构策略 |
|---|---|---|---|
| **桌面端控制面与配置路径** | [app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `dist/main.mjs.map` -> `src/constants/appConfig.ts`、`src/modules/app/proxy-manager.ts` | 目录规划清晰（`chrome-bin` / `firefox-bin` / `browser-cache` / 独立二进制守护进程 Seed 机制） | 推荐采用 **Tauri (Rust)** 或 **Electron**；废除客户端硬编码密钥，改为用户主密钥 + HKDF 按 Profile 派生 DEK |
| **指纹配置生成（Chrome / Firefox）** | [app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `dist/main.mjs.map` -> `src/modules/browser/browser-manager/utils/genFingerprintConfig/genChromeFingerprintConfig.ts` 与 `genFirefoxFingerprintConfig.ts` | 完整的指纹字段清单（UA Metadata、Canvas、WebGL、WebGPU、Audio、ClientRects、Fonts、SpeechSynthesis、WebRTC、SSL Blacklist、PortScan、Battery/Network/Bluetooth、VirtualCamera）与 IP 联动推导逻辑 | 1. 修正原实现中 `clientRectsNoiseFactorY` 复用 X 值的缺陷；2. 引入**真实设备画像库 + 一致性规则校验**；3. 配置改由匿名管道/内存句柄注入内核，替代静态密钥落盘 `lumi.conf` |
| **内核版本管理与拉起封装** | [app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `dist/main.mjs.map` -> `src/modules/browser/core-manager/CoreManagerUtils.ts`、`index.ts`；[371.mjs](file:///d:/RoxyBrowser/resources/app.asar) (`chrome-wrapper.mjs`)、[812.mjs](file:///d:/RoxyBrowser/resources/app.asar) (`firefox-wrapper.mjs`) | 按主版本隔离内核目录（`pending` / `old` 安全热更新目录）、双内核抽象接口 | **恢复 Chromium 原生 Sandbox**（去除默认 `--no-sandbox`）；控制通道减少对常驻 `Runtime.enable` CDP 的依赖，规避反爬探测 |
| **启动前/运行态/退出生命周期** | [app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `dist/main.mjs.map` -> `src/modules/browser/browser-manager/beforeLaunchTask.ts`、`constants.ts`、`AfterLaunchTask` (`xg`) | 非常完善的启动流水线（内存/磁盘检查 -> 代理探测与变更熔断 -> 缓存同步 -> 指纹生成 -> 拉起）及运行期 8 秒 IP 变更监控弹窗 | 将 IP 漂移监测与熔断下沉到**本地网络网关层**（毫秒级阻断），避免页面在 8 秒轮询间隔内已用新 IP 发包泄漏 |
| **本地网络代理守护进程** | [roxynet.exe](file:///d:/RoxyBrowser/resources/roxynet-seed/roxynet.exe)；[app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `src/modules/roxynet/index.ts`、`util.ts`、`src/modules/appServer/roxynet-receiver.ts`、`src/utils/probe-proxy.ts` | 独立原生进程与控制面解耦、本地动态端口回报机制、代理链思路 | **全面升级为嵌入式 `sing-box` 多协议网关**：支持全量订阅协议、原生 `detour` 链式拨号、每窗口独立端口 + 独立远程 DNS、UDP/QUIC 联动防泄漏 |
| **扩展管理与自动化标签控制** | [automation-control.js](file:///d:/RoxyBrowser/resources/app.asar.unpacked/resources/automation-control-extension/automation-control.js)、[manifest.json](file:///d:/RoxyBrowser/resources/app.asar.unpacked/resources/automation-control-extension/manifest.json)；[app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `src/modules/extension/ExtensionManager.ts` | 自动化接管状态可视化（Tab Group 标记与释放后自动还原）、扩展 ID 计算与固定栏同步 | 保留扩展按 Profile 隔离与只读硬链接复用，降低磁盘占用 |
| **IP 变更阻断页 / 域名屏蔽页** | [blockDomain.html](file:///d:/RoxyBrowser/resources/app.asar.unpacked/dist/web/blockDomain.html)、[ip-change-modal.ejs](file:///d:/RoxyBrowser/resources/app.asar) (`dist/web/html-template/ip-change-modal.ejs`)、[language.json](file:///d:/RoxyBrowser/resources/app.asar.unpacked/dist/web/electron/language.json) | 国家代码到 `appLocale` / `acceptLang` 的映射表、拦截页交互体验 | 扩展国家映射表（补齐区域语言偏好权重 `q=`、货币与数字格式、对应 SpeechSynthesis 语音库） |
| **多窗口同步群控（可选二期）** | [roxy-sync.exe](file:///d:/RoxyBrowser/resources/roxy-sync-seed/roxy-sync.exe)；[app.asar](file:///d:/RoxyBrowser/resources/app.asar) 内 `src/modules/sync-control/` | 独立轻量原生二进制捕获主控窗口键鼠事件并广播 | 作为 Phase 3 独立可选插件，不耦合核心隔离链路 |

### 2.2 开源主底座与生态参考项目

| 领域 | 推荐开源项目 | 协议 | 在本方案中的定位 |
|---|---|---|---|
| **桌面端主二开底座** | [mouzhai163/mz-browser](https://github.com/mouzhai163/mz-browser)（源自 [Simprint/simprint](https://github.com/Simprint/simprint)） | AGPL-3.0 | **核心主底座**（Tauri 2 + React 19 + Rust 2024 + SQLite），直接复用其环境管理、同源设备画像自洽、启动指纹生效确认、RPA、同步器与分档本地 HTTP API |
| **双内核与补丁流水线** | [mouzhai163/browser-kernel](https://github.com/mouzhai163/browser-kernel)（源自 `Simprint/simprint-browser-kernel`） | AGPL-3.0 | **主内核来源**：提供 Windows x64 定制 Chromium 155–157 与 Camoufox Firefox 158 预编译包及 `overlay/driver` 补丁构建工程 |
| **备选开源独立内核** | [daijro/camoufox](https://github.com/daijro/camoufox)、[adryfish/fingerprint-chromium](https://github.com/adryfish/fingerprint-chromium) | MPL-2.0 / BSD | 独立开源 C++ 反检测 Firefox / Ungoogled-Chromium 备选内核与补丁实现参考 |
| **多协议代理与订阅核心** | [SagerNet/sing-box](https://github.com/SagerNet/sing-box)（Go） | GPL-3.0 | 嵌入自研 `services/net-gateway`，替代/升级现有本地 Mihomo 连接，提供全协议订阅、原生 `detour` 链式代理与每窗口独立远程 DNS |
| **指纹与泄漏验证基准** | `abrahamjuliot/creepjs`、BrowserLeaks、PixelScan、FingerprintJS BotD | — | 构建自动化对抗回归门禁测试集 |

### 2.3 `mz-browser` 底座模块复用与重点改造清单

| `mz-browser` 现有路径 | 处理策略 | 具体改造目标 |
|---|---|---|
| `src-tauri/src/domain/`、`persistence/`、`services/environment/` | **直接复用 + 扩展表** | 保留设备画像自洽与启动指纹生效确认机制；新增 `subscriptions`、`proxy_nodes`、`profile_network_bindings` 表及 Profile 独立 DEK 加密 |
| `src-tauri/src/infrastructure/mihomo/`、`services/mihomo/` | **核心重构升级** | 从“连接外部/本地 Clash 节点”升级为**内置受管 `services/net-gateway`（Go + 嵌入 `sing-box`）**，支持多订阅源 3-Way Diff、链式落地、每窗口独立端口/DNS、真连接体检与 IP 漂移毫秒级熔断 |
| `src-tauri/src/infrastructure/runtime/`、`services/window/` | **强隔离加固** | 注入 `ProcessIsolator` Trait（Windows Job Object 内存配额与零僵尸回收）、净化代理环境变量、重定向 `TEMP/TMP/GrShaderCache` 至 Profile 内部、接入 `pending/old` 原子内核回滚 |
| `src-tauri/src/local_api/`、`mcp/`、`automation/` | **直接复用** | 沿用其 5 档权限隔离的本地 HTTP 接口（`127.0.0.1:37110`）、拟人 RPA 与同步器 |

---

## 3. 推荐总体技术架构与新项目目录规划

### 3.1 系统总体架构图

```mermaid
flowchart TB
    subgraph Control["控制面 (Tauri + Rust / React + TypeScript)"]
        UI["工作台 UI (环境管理 / 订阅池 / 体检监控)"]
        Life["Lifecycle Manager (PreLaunch / RuntimeGuard / PostExit)"]
        Persona["Persona & Consistency Engine (真实设备画像库 + 强校验)"]
        SubMgr["Subscription Manager (多格式解析 / 3-Way Diff / 冲突检测)"]
        Store["加密本地库 (SQLite + SQLCipher + Profile DEK)"]
    end

    subgraph NetGW["本地网络隔离守护进程 (Go + Embedded sing-box)"]
        RPC["本地控制 RPC (Named Pipe / 127.0.0.1 + Bearer Token)"]
        InPool["每窗口独立 Inbound (独立端口 + 一次性认证)"]
        Route["强隔离路由器 (Strict Pinning + 专属远程 DNS + Fail-Closed)"]
        OutPool["Outbound 资源池 (订阅节点 + 静态落地代理 + Detour 链)"]
        Guard["实时出口 IP 探针与熔断器"]
        RPC --> Route
        InPool --> Route --> OutPool
        Guard -.-> OutPool
    end

    subgraph Runtime["OS 强隔离运行层 (Windows Job Object / Linux cgroups)"]
        subgraph K1["Profile 1 (定制 Chromium 内核)"]
            C1["独立 user-data-dir / tmp / ShaderCache / DEK"]
            P1["C++ 指纹引擎 (通过匿名管道读取配置)"]
        end
        subgraph K2["Profile 2 (定制 Chromium 内核)"]
            C2["独立 user-data-dir / tmp / ShaderCache / DEK"]
            P2["C++ 指纹引擎 (通过匿名管道读取配置)"]
        end
    end

    UI --> Life
    UI --> SubMgr
    Life --> Persona
    Life --> Store
    SubMgr --> Store
    Life -->|热注册路由/探活| RPC
    Life -->|匿名管道注入指纹配置 + JobObject 拉起| K1
    Life -->|匿名管道注入指纹配置 + JobObject 拉起| K2
    K1 -->|强制走专属入口| InPool
    K2 -->|强制走专属入口| InPool
    Guard -.->|IP 漂移/断线事件| Life
```

### 3.2 新工作空间推荐 Monorepo 目录骨架

```text
anti-detect-browser/
├── apps/
│   └── desktop/                       # 桌面端控制面 (Tauri + Rust 后端 + React/TS 前端)
│       ├── src-tauri/                 # Rust 核心: 进程隔离(JobObject/cgroups)、管道注入、加密存储
│       └── src/                       # 前端 UI: Profile 列表、设备画像编辑器、订阅节点池、体检仪表盘
├── services/
│   └── net-gateway/                   # Go 本地网络隔离守护进程 (内嵌 sing-box)
│       ├── cmd/gateway/               # 主入口与 Named Pipe / HTTP RPC 服务
│       ├── internal/subscription/     # 订阅解析器 (Base64 / Clash YAML / Sing-box JSON / URI)
│       ├── internal/pool/             # 节点池、3-Way Diff、真连接测速与落地 IP 画像探测
│       ├── internal/router/           # 每 Profile 动态热插拔 Inbound/Outbound/DNS 路由
│       └── internal/guard/            # 运行期 IP 漂移监测与 Fail-Closed 熔断器
├── packages/
│   ├── protocol/                      # 跨语言契约 (Protobuf / JSON Schema: 指纹配置、Gateway RPC)
│   └── persona-engine/                # 真实设备画像库、跨维度一致性规则校验器、确定性种子生成器
├── patches/
│   └── chromium/                      # 定制 Chromium C++ 补丁集 (按模块编号维护)
│       ├── series                     # 补丁应用顺序清单
│       ├── 001-config-pipe-loader.patch
│       ├── 002-navigator-ua-worker.patch
│       ├── 003-canvas-webgl-webgpu-noise.patch
│       ├── 004-fonts-clientrects.patch
│       ├── 005-audio-media-virtualcam.patch
│       ├── 006-webrtc-net-portscan.patch
│       └── 007-anti-webdriver-stealth-ipc.patch
├── data/
│   ├── personas/                      # 真实物理机采集的设备画像样本库 (Win10/11, macOS, Linux)
│   ├── fonts-packs/                   # 跨 OS 仿真所需的核心开源/合规字库映射包
│   └── geo-locales/                   # 国家 -> 语言权重/时区/SpeechVoices 权威映射表
└── tests/
    └── anti-detect/                   # 自动化对抗验证脚本 (CreepJS / BrowserLeaks / TLS JA4 / 端口扫描自测)
```

### 3.3 跨平台 Rust Trait 与双内核抽象层设计

控制面约 85% 代码（UI、Persona 引擎、SQLite、Go 网关）天然跨平台；仅将剩余 ~15% 的 OS 与内核差异收口至 `apps/desktop/src-tauri/src/platform/` 下的 4 个 Trait，使用 `#[cfg(target_os = "...")]` 条件编译，实现 **Windows 首发、后续零重构扩展 macOS / Linux**：

| Trait 抽象 | 核心职责 | Windows 首发实现 | macOS 扩展实现 | Linux 扩展实现 |
|---|---|---|---|---|
| `ProcessIsolator` | 隔离进程树拉起、内存限额、防僵尸回收 | **Job Object** (`KILL_ON_JOB_CLOSE` + 内存配额) | 独立进程组 `setpgid` + 监控回收 | **cgroups v2** + `PR_SET_PDEATHSIG` |
| `ConfigChannel` | 指纹配置零落盘一次性安全注入 | 匿名管道 / 可继承 Handle / Named Pipe | Unix `pipe()` FD / Unix Domain Socket | `memfd_create` / Unix Domain Socket |
| `KeyVault` | 保护本地主密钥（派生各 Profile DEK） | Windows DPAPI / Credential Manager | macOS Keychain | Secret Service (`libsecret`) |
| `KernelDriver` | 屏蔽双内核配置格式与控制协议差异 | **Phase 1：`CamoufoxDriver`**（C++ 级环境变量/JSON 注入）<br>**Phase 2：`CustomChromiumDriver`**（匿名管道注入 + 私有 IPC） | 同接口复用，仅替换内核二进制路径（`.app`） | 同接口复用，仅替换 ELF 内核路径 |

---

## 4. 核心模块一：真实环境模拟体系（Realistic Simulation Engine）

### 4.1 真实设备画像与确定性派生模型

每个 Profile 创建时从 `data/personas/` 中抽取一条**完整的真实物理机基线**，并生成不可逆的 256-bit `profile_seed`：

- **确定性噪声派生公式**：
  $$\text{noise\_key}(\text{feature}) = \text{HMAC-SHA256}(\text{profile\_seed},\ \text{feature\_tag})$$
  确保 Canvas、WebGL、Audio、ClientRects、MediaDeviceId 在同一 Profile 生命周期内**永久稳定**（重启不变），跨 Profile 彼此独立且符合真实分布。

### 4.2 跨维度一致性强校验规则矩阵

在 Profile 创建和启动前，`persona-engine` 强制执行以下一致性断言（不通过则禁止生成或自动修正）：

| 校验维度 | 强绑定约束规则 |
|---|---|
| **OS ↔ UA ↔ Client Hints** | `navigator.userAgent`、`Sec-CH-UA-Platform`、`Sec-CH-UA-Platform-Version`、`Sec-CH-UA-Arch`、`navigator.platform` 与底层内核主版本必须完全匹配 |
| **OS ↔ GPU ↔ 图形能力** | `UNMASKED_VENDOR_WEBGL` / `UNMASKED_RENDERER_WEBGL`、WebGL 扩展清单、`MAX_TEXTURE_SIZE`、Shader 精度、WebGPU Adapter 必须源自同一真实 GPU 样本，且与声明 OS 兼容（如 macOS 禁止出现 Direct3D11 ANGLE） |
| **OS ↔ 屏幕与 DPI** | `screen.width/height`、`availWidth/availHeight`（扣除对应 OS 真实任务栏/Dock 高度）、`devicePixelRatio`、`colorDepth` 必须符合常见真实物理显示器组合 |
| **OS ↔ 字体与排版** | 字体枚举白名单必须符合声明 OS 的默认系统字体分布；**首选同 OS 内仿真**（Windows 宿主机优先仿真 Windows 设备），跨 OS 仿真时须启用对应字体替换映射 |
| **IP ↔ 地域 ↔ 时间 ↔ 语言** | 由启动前实时探测到的真实落地 IP 自动推导并强同步：`ICU TimeZone`（含夏令时规则）、`Intl.DateTimeFormat`、`Accept-Language`、`navigator.languages`、`Geolocation`（加自然精度抖动）、`SpeechSynthesis` 语音列表 |
| **传输层 ↔ 浏览器版本** | TLS JA3/JA4（BoringSSL Cipher 顺序、扩展、GREASE、ALPN）与 HTTP/2 `SETTINGS` 帧必须与声明的 Chromium 主版本天然一致（**优先由同版本 Chromium 原生 BoringSSL 发出，禁止中间件破坏 TLS 指纹**） |

### 4.3 定制 Chromium 内核 C++ Patch 清单

> [!IMPORTANT]
> 所有指纹覆写必须在 C++ 渲染/网络层生效，且**必须覆盖主页面、同源/跨域 `iframe`、`about:blank`、Web Worker、SharedWorker 与 ServiceWorker**，杜绝跨上下文校验穿帮。

| Patch 模块 | Chromium 源码关键位置 | 核心改造设计 |
|---|---|---|
| **配置安全加载** | `chrome/app/`、`content/browser/`、`content/renderer/` | 通过控制面传入的**匿名管道句柄（Windows Handle / Unix FD）**在启动瞬间读取配置到受保护内存，随后关闭句柄；Browser 进程通过 Mojo IPC 将只读指纹结构同步到所有 Renderer / Worker 进程，**磁盘零明文留存** |
| **身份与基础环境** | `third_party/blink/renderer/core/frame/navigator*`、`worker_navigator*`、`screen*`、`content/common/user_agent.cc` | 统一覆写 UA、Client Hints、HardwareConcurrency、DeviceMemory、MaxTouchPoints、Platform、Screen/DPR、Plugins（标准 5 个 PDF 插件结构） |
| **时区与定位** | `third_party/icu/`、`v8/src/date/`、`services/device/geolocation/` | 进程级锁定 ICU TimeZone；拦截 Geolocation Provider 返回伪造经纬度与精度 |
| **Canvas 2D** | `third_party/blink/renderer/modules/canvas/canvas2d/`、`offscreencanvas/` | 在 `toDataURL`、`toBlob`、`getImageData` 导出管线中，对非纯色/非透明像素基于 `profile_seed` 施加确定性 RGB 最低位 ±1 微扰；保证同一图像重复读取结果一致、肉眼无失真 |
| **WebGL / WebGPU** | `third_party/blink/renderer/modules/webgl/`、`webgpu/`、`gpu/command_buffer/` | 覆写 Vendor/Renderer/参数上限表/扩展列表；对 `readPixels` 结果注入确定性微扰；同步适配 WebGPU `GPUAdapterInfo` |
| **字体与 ClientRects** | `third_party/blink/renderer/platform/fonts/`、`core/dom/element.cc`、`range.cc` | 在 `FontCache` / `SkFontMgr` 过滤宿主机额外字体，仅暴露画像白名单字体；对 `getBoundingClientRect` / `getClientRects` 的 X/Y 分别使用独立确定性微偏移因子，并维持 `width = right - left` 几何自洽 |
| **音频与虚拟外设** | `third_party/blink/renderer/modules/webaudio/`、`mediastream/`、`media/capture/video/` | 对 `AudioBuffer::getChannelData` / `AnalyserNode` 注入极低幅确定性噪声；持久化伪造 `enumerateDevices` 的 `deviceId`/`groupId`；支持挂载 Profile 内虚拟摄像头视频流 |
| **网络防泄漏与端口扫描拦截** | `net/socket/`、`services/network/`、`third_party/webrtc/p2p/` | 1. 强制 WebRTC `disable_non_proxied_udp` 与 ICE Candidate 过滤/公网 IP 映射；2. 在 `net` 层默认拒绝网页脚本访问 `127.0.0.1`、`::1`、`localhost`、`0.0.0.0` 及 RFC1918 私网段（仅放行白名单）；3. 根据网关回传的 UDP 能力动态开关 QUIC |
| **反自动化与无痕控制** | `third_party/blink/renderer/core/frame/navigator.cc`、`content/browser/devtools/` | 1. 彻底移除 `navigator.webdriver` 与 `cdc_` 标志；2. **默认不开启 `--remote-debugging-port`**，控制面与内核通过内置私有 Mojo/IPC 通道完成 Cookie/标签/窗口同步；若用户主动开启自动化模式，则采用按需连接且屏蔽 `Runtime.enable` 序列化副作用的隐身模式 |

---

## 5. 核心模块二：全维度强隔离体系（Isolation Architecture）

### 5.1 存储与隐性状态隔离

每个 Profile 独占目录 `data/profiles/<profile_id>/`，结构如下：

```text
data/profiles/<profile_id>/
├── user-data/                  # Chromium --user-data-dir (Cookie/IndexedDB/LocalStorage/SW/Extensions)
│   └── Default/
│       ├── Network/            # Cookies, TransportSecurity(HSTS), Trust Tokens, Reporting
│       ├── Cache/              # HTTP Cache / ETag / Alt-Svc
│       └── GrShaderCache/      # 独立 GPU Shader 缓存，杜绝跨窗口共享
├── tmp/                        # 显式重定向 TEMP/TMP，退出时自动清空
├── crashpad/                   # 独立崩溃转储目录
├── virtual-media/              # 该环境专属虚拟摄像头/麦克风素材
└── meta.enc                    # 由 Profile DEK 加密的元信息与快照版本号
```

**关键防串联措施**：
- **隐性 Supercookie 全隔离**：HSTS（`TransportSecurity`）、TLS Session Tickets、Alt-Svc、HTTP Cache、DNS Cache、Favicon Cache、GPU Shader Cache 全部锁定在 `user-data/` 内，并支持按项一键重置。
- **凭证密钥隔离**：禁用共享宿主机默认 Keychain / Windows Credential Manager 密钥，为每个 Profile 注入独立派生存储密钥（DEK），防止同机多号互解 Cookie 数据库。
- **扩展只读复用**：扩展源码包存放于全局只读目录，Profile 内仅保留各自独立的扩展存储数据（`Local Extension Settings` / `IndexedDB`），既省空间又防状态串流。

### 5.2 OS 与进程级隔离

- **保留 Chromium 原生 Sandbox**：严格避免无脑传递 `--no-sandbox` 与 `--disable-setuid-sandbox`，保障渲染进程与宿主机 OS 边界隔离。
- **进程树绑定与资源配额**：
  - **Windows**：为每个 Profile 创建独立 **Job Object**，开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 并设置内存上限，控制面退出或窗口关闭时确保所有子进程（GPU/Network/Renderer）彻底回收，零僵尸进程。
  - **Linux**：使用 **cgroups v2** 限定单 Profile 内存/CPU 上限，防止多开 OOM 拖垮整机。
- **环境变量净化**：拉起浏览器子进程时显式覆写 `TEMP`、`TMP`、`TMPDIR`、`XDG_CACHE_HOME`、`CRASHPAD_DB_PATH` 指向 Profile 内部目录，并清洗宿主机可能干扰代理的 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY` 环境变量。
- **进阶高敏隔离预留（可插拔 Runtime）**：将进程拉起抽象为 `BrowserRuntime` 接口，默认使用 `LocalProcessRuntime`，后续高敏场景可平滑扩展为 `LinuxNetnsRuntime`（独立 `netns` + TUN 虚拟网卡，实现 OS 内核级 TCP/IP 栈隔离）或 `MicroVMRuntime`。

---

## 6. 核心模块三：内置节点订阅与代理隔离网关（Subscription & Net-Gateway）

### 6.1 网关架构与热插拔机制

- **实现选型**：独立 Go 守护进程（`net-gateway`），以 Library 形式嵌入 **`SagerNet/sing-box`**。
- **零中断热加载**：禁止“修改任一窗口代理 -> 重写配置 -> 重启整个代理进程”。通过本地 RPC 动态向运行中的网关实例注册/注销单个 Profile 的路由上下文：
  - 每个运行中的 Profile 分配 **独立本地监听端口 + 随机一次性用户名密码**（Windows 可进一步升级为 Named Pipe / Unix Domain Socket）。
  - 为该 Profile 独立创建 `Outbound`（或 `Detour` 链）、独立连接池与独立远程 DNS 上下文。
  - **Fail-Closed 路由尾规则**：所有未明确匹配的流量默认走 `block`，**严禁存在 `direct` 兜底规则**。

### 6.2 节点订阅全生命周期与防踩坑设计

1. **多格式订阅解析与隔离拉取**
   - 支持 Base64 URI 集合、Clash/Mihomo YAML、Sing-box JSON、SIP008 及单节点链接批量导入。
   - 覆盖主流协议：`VLESS (Reality/Vision)`、`VMess`、`Trojan`、`Shadowsocks`、`Hysteria2`、`TUIC`、`WireGuard`、`SOCKS5`、`HTTP(S)`、`SSH`。
   - 自动解析 `Subscription-Userinfo` 响应头展示已用流量与到期时间；拉取订阅仅通过控制面独立通道完成，绝不借用业务 Profile 网络。
2. **节点稳定标识与 3-Way Diff（防止订阅刷新导致窗口静默换节点）**
   - 禁止用节点名或索引绑定 Profile，必须使用稳定指纹：
     `node_uid = SHA256(protocol + server + port + credential_hash + transport_params)`
   - 订阅刷新执行增量比对：**已被 Profile 绑定的节点若从订阅中消失，不得删除或自动漂移，必须标记为 `orphaned`（保留旧配置快照）**；下次启动该 Profile 时若节点不通，强制阻断并提示用户手动更换。
3. **双代理模式（直用节点 vs 链式落地）**
   - **直用模式（Direct Node）**：Profile 直接绑定某条订阅节点，适合多账号普通浏览、调研、采集。
   - **链式模式（Relay + Landing Chain，推荐高风控）**：Profile 流量经由 `sing-box` 的 `detour` 字段，先走**高速订阅中转节点**，再拨号至**独享静态住宅/ISP 代理**落地——同时获得高速低延迟与高纯净住宅 IP。
4. **节点真实环境体检引擎**
   - 批量执行真连接 HTTPS 测速，并经由该节点自身隧道探测落地出口画像：`exit_ip`、`country/city`、`timezone`、`lat/lon`、`ASN/ISP`、`ip_type (residential/isp/datacenter)`、`udp_supported`。
5. **每窗口 DNS 隔离与 UDP/WebRTC 协同**
   - 每个 Profile 的 DNS 解析强制绑定 `detour: <profile_outbound_tag>`，确保 DNS 出口与网页流量出口 100% 一致。
   - 若节点探测支持 UDP Relay -> 允许 WebRTC/QUIC 走该节点 UDP 隧道；若不支持 UDP -> 网关丢弃非白名单 UDP，且通知内核自动关闭该 Profile 的 QUIC 与非代理 UDP。
6. **防碰撞独占锁与 IP 漂移守卫（Anti-Drift Guard）**
   - 实时统计每个 `node_uid` 与 `exit_ip` 的绑定窗口数，支持开启“单节点独占”或“同业务分组同 IP 碰撞告警”。
   - 网关层在 Profile 运行期按间隔经该 Profile 专属出站探测出口 IP；若检测到中转节点负载均衡切换了出口 IP/国家且 Profile 开启了锁定策略，**网关层立即熔断新连接**并通知控制面弹窗提示。

### 6.3 本地 Gateway RPC 接口契约

仅监听 `127.0.0.1:<ephemeral_port>`（或 Named Pipe），所有请求携带启动时随机生成的 `Authorization: Bearer <session_token>`：

| 接口路径 | 方法 | 说明 |
|---|---|---|
| `/v1/health` | `GET` | 探活与网关版本/活跃路由数统计 |
| `/v1/nodes/probe` | `POST` | 批量对指定节点列表执行真连接测速、出口 IP 画像与 UDP 能力体检 |
| `/v1/profiles/{profile_id}/bind` | `POST` | 热注册某 Profile 的独立 Inbound、Outbound（支持单节点或 Detour 链）、专属远程 DNS 与熔断策略；返回本地独占监听端口、一次性鉴权凭据与本次探测到的真实出口画像 |
| `/v1/profiles/{profile_id}/switch` | `POST` | 运行中热切换单个 Profile 的出站节点（可选同时重置该 Profile 连接池） |
| `/v1/profiles/{profile_id}/unbind` | `DELETE` | 优雅关闭并注销该 Profile 的 Inbound、连接池与 IP 守卫任务 |
| `/v1/events/stream` | `GET (SSE)` | 推送网关实时事件（`ip_drifted`、`proxy_down`、`circuit_opened`、`traffic_stats`） |

### 6.4 核心本地数据模型（SQLite + SQLCipher）

```sql
-- 1. 真实设备画像模板表
CREATE TABLE device_personas (
  id TEXT PRIMARY KEY,
  os_family TEXT NOT NULL,              -- windows / macos / linux
  os_version TEXT NOT NULL,
  cpu_arch TEXT NOT NULL,               -- x86_64 / arm64
  gpu_vendor TEXT NOT NULL,
  gpu_renderer TEXT NOT NULL,
  screen_preset_json TEXT NOT NULL,     -- 分辨率 / availHeight / DPR / colorDepth
  webgl_caps_json TEXT NOT NULL,        -- 扩展集 / 参数上限 / Shader 精度
  font_whitelist_json TEXT NOT NULL,    -- 目标 OS 真实系统字体集
  source_tag TEXT                       -- 采样来源标识
);

-- 2. 订阅源表
CREATE TABLE subscriptions (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  url_encrypted TEXT NOT NULL,
  update_interval_min INTEGER DEFAULT 720,
  upload_bytes INTEGER,
  download_bytes INTEGER,
  total_bytes INTEGER,
  expire_at INTEGER,
  fetch_via_node_uid TEXT,              -- 拉取订阅本身是否经控制面指定代理
  last_synced_at INTEGER
);

-- 3. 标准化节点池表
CREATE TABLE proxy_nodes (
  node_uid TEXT PRIMARY KEY,            -- SHA256(protocol+server+port+cred+transport)
  subscription_id TEXT,                 -- NULL 表示手动添加的静态/住宅代理
  name TEXT NOT NULL,
  protocol TEXT NOT NULL,               -- vless/vmess/trojan/ss/hysteria2/tuic/wg/socks5/http/ssh
  outbound_config_encrypted TEXT NOT NULL,
  status TEXT DEFAULT 'active',         -- active / orphaned / disabled
  latency_ms INTEGER,
  exit_ip TEXT,
  exit_country TEXT,
  exit_city TEXT,
  exit_timezone TEXT,
  exit_lat REAL,
  exit_lon REAL,
  exit_asn TEXT,
  ip_type TEXT,                         -- residential / isp / datacenter / unknown
  udp_supported INTEGER DEFAULT 0,
  last_checked_at INTEGER
);

-- 4. 浏览器环境（Profile）主表
CREATE TABLE profiles (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  group_id TEXT,
  persona_id TEXT NOT NULL REFERENCES device_personas(id),
  profile_seed_encrypted TEXT NOT NULL, -- 256-bit 确定性种子
  dek_wrapped TEXT NOT NULL,            -- 主密钥包裹的 Profile 独立数据密钥
  core_version TEXT NOT NULL,
  fingerprint_overrides_json TEXT,      -- 允许在一致性约束内的合法微调项
  storage_sync_policy_json TEXT,        -- Cookie/LocalStorage/IndexedDB/扩展同步开关
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

-- 5. Profile 网络绑定与防漂移策略表
CREATE TABLE profile_network_bindings (
  profile_id TEXT PRIMARY KEY REFERENCES profiles(id),
  mode TEXT NOT NULL,                   -- 'direct_node' | 'chain' | 'custom_proxy'
  primary_node_uid TEXT REFERENCES proxy_nodes(node_uid),
  landing_node_uid TEXT REFERENCES proxy_nodes(node_uid),
  sync_timezone_from_ip INTEGER DEFAULT 1,
  sync_locale_from_ip INTEGER DEFAULT 1,
  sync_geo_from_ip INTEGER DEFAULT 1,
  webrtc_policy TEXT DEFAULT 'proxy_altered',
  enforce_unique_ip INTEGER DEFAULT 0,
  block_on_ip_change INTEGER DEFAULT 1,
  block_on_country_change INTEGER DEFAULT 1,
  bound_exit_ip TEXT,
  bound_country TEXT
);
```

---

## 7. 环境完整生命周期时序

```mermaid
sequenceDiagram
    participant User as 用户 / API
    participant Ctrl as 控制面 (Tauri/Rust)
    participant GW as 本地隔离网关 (sing-box)
    participant Core as 定制 Chromium 内核

    User->>Ctrl: 启动 Profile P1
    Ctrl->>Ctrl: 1. 磁盘/内存检查 + Persona 一致性校验 + 同IP碰撞检查
    Ctrl->>GW: 2. POST /v1/profiles/P1/bind (节点/链式配置 + 熔断规则)
    GW->>GW: 分配独立端口+随机Token + 专属远程DNS + 启动IP探针
    GW-->>Ctrl: 返回 local_proxy + real_exit_ip/country/timezone/geo/udp_ok

    alt 代理不通 或 IP/国家漂移且命中拦截策略
        Ctrl->>GW: DELETE /v1/profiles/P1/unbind
        Ctrl-->>User: 阻断启动并明确提示原因 (Fail-Closed)
    else 校验通过
        Ctrl->>Ctrl: 3. 基于 real_exit_ip 对齐时区/语言/Geo/WebRTC/QUIC策略
        Ctrl->>Ctrl: 4. 准备独立目录 (user-data/tmp/DEK) 并创建匿名配置管道
        Ctrl->>Core: 5. 在 JobObject/cgroup 中拉起进程 (传入管道句柄 + 独立环境变量)
        Core->>Ctrl: 6. 从管道一次性读取指纹配置并立即销毁句柄
        Core->>GW: 7. 所有流量与DNS经由独占端口走指定节点/链式出站
        Ctrl-->>User: 窗口就绪
    end

    Note over GW,Ctrl: 运行期：网关持续监测出口 IP
    GW-->>Ctrl: SSE 事件: ip_drifted (已触发网关层熔断)
    Ctrl-->>User: 弹窗阻断提示 (继续/切换节点/关闭)

    User->>Ctrl: 关闭 Profile P1
    Ctrl->>Core: 优雅退出并等待 SQLite WAL 刷盘
    Ctrl->>Ctrl: 回收 JobObject/cgroup + 清理 tmp/ + 可选加密同步缓存
    Ctrl->>GW: DELETE /v1/profiles/P1/unbind (销毁连接池与监听端口)
```

---

## 8. 自动化对抗验证与验收标准

每次内核补丁更新或网关发版前，需运行 `tests/anti-detect/` 自动化验证流水线，所有核心项必须通过：

| 验证维度 | 测试基准 / 工具 | 验收标准 |
|---|---|---|
| **指纹真实性与一致性** | CreepJS、PixelScan、BrowserScan | `Lies = 0`；Worker / SharedWorker / iframe 与主线程 Navigator、UA、时区、语言 100% 一致；重启同一 Profile 后 Canvas/WebGL/Audio 哈希保持稳定 |
| **网络与协议栈隔离** | BrowserLeaks (IP/DNS/WebRTC)、`tls.peet.ws` (JA3/JA4/H2) | 出口 IP = DNS 解析归属地 = WebRTC 暴露 IP = 代理出口；无宿主机局域网 IP 泄漏；JA4 与同版本官方 Chrome 一致；本地端口扫描测试脚本全部被拦截 |
| **多窗口并发零串流** | 自建并发回归脚本（同时拉起 5 个不同国家节点窗口 + 1 条链式代理窗口） | 同时访问回显服务端，各自出口 IP、DNS、Cookie、HSTS、LocalStorage、Temp 零交叉；热关闭或切换其中一个窗口节点时，其余 5 个窗口长连接零中断 |
| **Fail-Closed 熔断测试** | 人工断掉上游代理 / 模拟出口 IP 切换 | 浏览器新请求 100% 被网关拒绝，宿主机网卡抓包（Wireshark）确认**零直连包逃逸** |
| **反自动化特征测试** | BotD、Sannysoft、Cloudflare Turnstile 测试页 | `navigator.webdriver === false`；无 `cdc_`、无常驻 `Runtime.enable` CDP 泄漏特征 |

---

## 9. 分阶段实施路线图与内核长期维护规范

> 基于 `mz-browser` + `browser-kernel` 二次开发，可将 Phase 1 从“数月搭基建”压缩到 **1–3 周直出强隔离订阅版成品**。

### Phase 1：底座跑通 + 订阅隔离网关落地（1–3 周）
- **核心交付**：
  1. 在 `F:` 盘克隆并编译跑通 `mz-browser` 底座，直接挂载 `browser-kernel`（Chromium 155–157 + Camoufox 158）验证本机双内核与启动指纹自检。
  2. 新增 `services/net-gateway`（Go + 嵌入 `sing-box`）并接入 Tauri 控制面：落地多格式节点订阅解析、`node_uid` 3-Way Diff 防漂移、直用/链式 `detour` 代理、每窗口独立端口 + 专属远程 DNS + Fail-Closed 熔断、节点真连接落地 IP 画像体检与前端订阅池 UI。
- **里程碑**：同机并发 5–10 窗口分别绑定不同订阅节点及链式静态住宅代理，通过 BrowserLeaks（IP/DNS/WebRTC 零泄漏）与 CreepJS 校验，单窗口热切节点其余窗口零断线。

### Phase 2：全维度强隔离加固 + 真实性深调（2–4 周）
- **核心交付**：
  1. 在 `infrastructure/runtime/` 补齐 **Windows Job Object** 进程树回收与内存限额、净化代理环境变量、重定向 `TEMP/TMP/GrShaderCache` 到 Profile 内部。
  2. 落地运行期网关层 IP 漂移毫秒级熔断弹窗、同节点/同出口 IP 独占冲突锁、每 Profile 独立 DEK 敏感配置加密。
  3. 建立 `tests/anti-detect/` 自动化对抗回归测试集，对现有 Chromium/Camoufox 内核做全项摸底（重点测本地端口扫描拦截、Worker 一致性、UDP/QUIC 防逃逸）。

### Phase 3：专属内核增量定制 + 团队协同与跨平台（按需演进）
- **核心交付**：
  1. 若实测发现特定风控短板，Fork `mouzhai163/browser-kernel` 在其 `overlay/` 追加极薄增量 C++ 补丁，每季度通过海外高配云主机按量编译发内部 Release。
  2. 按团队需求扩展：内部私有 MinIO/S3 加密同步 Profile 与共享订阅池、逐步补齐 macOS / Linux Trait 实现。

### 9.3 长期内核维护与升级规范（个人/小团队可持续模型）

1. **平时零编译跟进**：优先直接消费 `mouzhai163/browser-kernel`（及上游 `Camoufox` / `fingerprint-chromium`）的预编译 Releases，经本地对抗回归测试全绿后写入内部版本清单即可。
2. **自定义补丁严守“Overlay + 极薄 Hook”**：90% 自研 C++ 代码放入 `overlay/` 独立目录，Chromium 原文件内仅保留 1–3 行调用 Hook；单分支对应单大版本（`port/manifest.toml` 管理）。
3. **升级节奏与老环境冻结**：每 **2–3 个大版本（约每季度）** 移植一次新 Chromium；**老 Profile 默认锁定原主版本不强升**，仅新 Profile 启用新版，防止账号环境突变。
4. **客户端原子热更与回滚**：借鉴 RoxyBrowser `pending/` + `old/` 机制，后台静默校验解压至 `pending/`，等旧版本所有窗口关闭后原子替换；若新内核启动指纹自检失败，自动秒级回滚至 `old/`。

---

### 9.1 本机开发前置准备（基于 Ryzen 7 5800H / 16GB RAM / RTX 3050 Ti / F 盘 409GB NVMe）

- **项目工作空间**：`<project_root>`（所有依赖缓存与构建产物锁死在项目 `.cache/` 与 `target/` 下，避免 `C:` 盘剩余空间被撑满）。
- **已验证就绪工具链**（遵循 **“本体放 `C:`（或 `F:\nvm`）+ 依赖与构建缓存放项目 `.cache/`”** 策略）：
  1. `Git 2.49.0`
  2. `Visual Studio Community 2022`（`17.14.9`，已含 MSVC `14.44.35207`、Windows 11 SDK `10.0.22621.0` / `10.0.26100.0` 及 WebView2 Runtime，**无需重装 VS Build Tools**）
  3. **Node.js `v26.13.1`（LTS） + `pnpm 12.23.0`**：安装于 `F:\nvm\v26.13.1`（零占用 `C:` 盘），通过根目录 `.nvmrc` 与 `scripts/use-project-cache.ps1` 自动注入会话 `PATH`（无需提权切换），`.npmrc`（`store-dir=./.cache/pnpm-store`）将 pnpm 存储锁定在项目内。
  4. **Rust 工具链**：`rustup`（`stable-x86_64-pc-windows-msvc`，`rustc 1.100.0` / `cargo 1.100.0`，本体位于 `%USERPROFILE%\.cargo\bin` 与 `%USERPROFILE%\.rustup`），依赖缓存通过 `scripts/use-project-cache.ps1` 指向 `<project_root>\.cache\cargo`。
  5. **Go `1.27.4` (`windows/amd64`)**：安装于 `%LOCALAPPDATA%\Programs\go\bin`（零 UAC），用于编译 `services/net-gateway`，模块与构建缓存通过 `scripts/use-project-cache.ps1` 指向 `<project_root>\.cache\go-mod` 与 `.cache\go-build`。

### 9.2 Phase 2 云端按需编译 Chromium 选型与省钱实践

本机 16GB 内存不适合直接编译 Chromium，Phase 2 推荐采用 **“计算实例按小时开停 + 独立 SSD 数据盘持久化源码与编译缓存”** 模式（推荐规格：**32 vCPU / 64 GB RAM / 500 GB NVMe 或 ESSD 云盘**，编译一次 Windows Chromium 约 1–1.5 小时，增量补丁重编仅 5–15 分钟）：

| 选型场景 | 推荐云厂商与地域 | 推荐实例与计费策略 | 优势与注意事项 |
|---|---|---|---|
| **国内账号 / 支付宝微信付款（最省事）** | **阿里云 / 腾讯云 — 海外地域（强烈推荐新加坡、东京或美西硅谷）** | 32C64G 计算型（如阿里云 `ecs.c7.8xlarge` / `c8i`）**按量付费或抢占式实例** + 独立 500GB ESSD 数据盘（存源码和 `sccache`） | **务必选海外地域**，直连 `chromium.googlesource.com` 拉 40GB 源码不卡顿；编完立即**释放计算实例只保留数据盘**，单次算力费约 ¥3–¥10；原生提供 Windows Server 2022 镜像 |
| **有外币卡 / 极致拉源码速度与低价** | **GCP（美西/台湾/新加坡）** 或 **AWS EC2（美西/新加坡）** | GCP `c3-standard-44` / `n2-standard-32` **Spot VM**，或 AWS `c7i.8xlarge` **Spot 实例** + 独立 500GB GP3/SSD 卷 | GCP 拉 Google 源码几乎走内网满速；Spot 算力单次编译仅约 \$0.3–\$1.0（¥2–¥7）；同样用完即释放算力只留数据盘 |
| **Phase 3 编 macOS 内核（按需）** | **GitHub Actions `macos-15-large`** 或 **Scaleway Apple Silicon** | 按分钟 / 按天计费 | AWS EC2 Mac 需按 24 小时起租成本较高，个人项目用 GitHub Actions 或按天租 Mac mini 更划算 |
