# 操作日志与回退记录 (Operation Log & Rollback Ledger)

> [!NOTE]
> 本文档为只追加（append-only）的工程操作台账，记录 `<project_root>` 的每一次环境配置、基线导入、构建验证与架构改造。每条记录均包含精确命令、验证结果、对应 Git Commit / Tag 与可执行回退方案。

---

## Entry #1 — 2026-11-28 01:55 (+08:00) | 同步架构设计文档与项目缓存配置

- **操作内容**：
  - 从前置调研对话（`e66a67aa-48e1-474f-ab7f-39b13b5abf4a`）同步设计文档至 `docs/design-doc.md`。
  - 新增 `docs/dev-setup.md`、`.npmrc`（`store-dir=./.cache/pnpm-store`）与 `scripts/use-project-cache.ps1`。
- **验证结果**：
  - 4 个文件均创建成功，`scripts/use-project-cache.ps1` PowerShell AST 解析 `0` 错误。
- **Git Commit / Tag**：纳入后续 `checkpoint/01-workspace-bootstrap` 统一提交。
- **回退命令**：
  ```powershell
  Remove-Item -Recurse -Force docs, scripts, .npmrc
  ```

---

## Entry #2 — 2026-11-28 02:33 (+08:00) | 安装本机开发工具链（Node v26.13.1 + pnpm / Rust / Go）

- **操作内容 & 原因**：
  1. **Node.js `v26.13.1` (LTS) + `pnpm 12.23.0`**：`nvm install lts` 因 `npmmirror` 302 重定向失败，改用官方 zip `https://nodejs.org/dist/v26.13.1/node-v26.13.1-win-x64.zip` 解压至 `F:\nvm\v26.13.1`，并在根目录写入 `.nvmrc`（`v26.13.1`）；在该目录前缀下通过 `npm install -g pnpm` 安装 `pnpm 12.23.0`（零占用 `C:` 盘，且避免 `nvm use` 触发 UAC）。
  2. **Rust (`rustup`)**：下载 `https://win.rustup.rs/x86_64` 并以 `-y --default-toolchain stable --default-host x86_64-pc-windows-msvc --profile default` 安装至 `%USERPROFILE%\.rustup` 与 `%USERPROFILE%\.cargo\bin`。
  3. **Go `1.27.4`**：下载官方 zip `https://go.dev/dl/go1.27.4.windows-amd64.zip` 解压至 `%LOCALAPPDATA%\Programs\go`（免 UAC），并将 `%LOCALAPPDATA%\Programs\go\bin` 追加到用户级 `PATH`。
  4. **升级激活脚本与文档**：更新 `scripts/use-project-cache.ps1`（自动读取 `.nvmrc` 置顶 Node/pnpm 路径并配置 `CARGO_HOME` / `GOMODCACHE` / `GOCACHE`）、`docs/design-doc.md`（9.1 节）与 `docs/dev-setup.md`。
- **验证结果**：
  - `node -v` -> `v26.13.1`；`pnpm -v` -> `12.23.0`（`F:\nvm\v26.13.1\pnpm.ps1`）
  - `rustc --version` -> `rustc 1.100.0 (0ef1bc386 2026-11-09)`；`cargo --version` -> `cargo 1.100.0 (3acc79c0c 2026-11-05)`
  - `go version` -> `go version go1.27.4 windows/amd64`
- **Git Commit / Tag**：脚本与文档更新纳入 `checkpoint/01-workspace-bootstrap`；工具链本体属于本机系统环境，不入库。
- **回退命令**：
  ```powershell
  # 卸载本次安装的 Node v26.13.1（含其中的 pnpm）
  Remove-Item -Recurse -Force "F:\nvm\v26.13.1"
  # 卸载 Rust
  & "$env:USERPROFILE\.cargo\bin\rustup.exe" self uninstall -y
  # 卸载 Go 并从用户 PATH 移除
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\go"
  $goBin = "$env:LOCALAPPDATA\Programs\go\bin"
  $p = ([Environment]::GetEnvironmentVariable("Path","User") -split ";" | Where-Object { $_ -and $_ -ne $goBin }) -join ";"
  [Environment]::SetEnvironmentVariable("Path", $p, "User")
  ```

---

## Entry #3 — 2026-11-28 02:34 (+08:00) | 初始化 Git 仓库并导入 `mouzhai163/mz-browser` 上游基线

- **操作内容**：
  - 在 `<project_root>` 执行 `git init`，添加上游源 `upstream = https://github.com/mouzhai163/mz-browser.git`。
  - 拉取 `upstream/main`（SHA: `bcde4713226f5a875728d9cf0b466396f05d146c`）并创建本地 `main` 分支与基线标签 `baseline/mz-browser-upstream`。
  - 在 `.gitignore` 末尾追加 `.cache/` 忽略规则，并提交工作区文档与缓存脚本形成里程碑 `checkpoint/01-workspace-bootstrap`。
- **验证结果**：
  - `git checkout -b main upstream/main` 无冲突完成；本地工作区文件（`docs/`、`scripts/`、`.npmrc`、`.nvmrc`）完整保留。
- **Git Commit / Tag**：
  - 上游基线 Tag：`baseline/mz-browser-upstream`（`bcde4713226f5a875728d9cf0b466396f05d146c`）
  - 工作区引导 Tag：`checkpoint/01-workspace-bootstrap`
- **回退命令**：
  ```powershell
  # 回到未添加任何本地文档/缓存配置的纯净上游源码状态
  git reset --hard baseline/mz-browser-upstream
  git clean -fd
  ```

---

## Entry #4 — 2026-11-28 02:45 (+08:00) | 配置 pnpm v12 工作区缓存并完成 `mz-browser` 底座全量验证

- **操作内容 & 原因**：
  - `pnpm 12.23.0` 不再从 `.npmrc` 读取 `store-dir` 与构建白名单，首次 `pnpm install` 触发 `ERR_PNPM_IGNORED_BUILDS`（`esbuild@0.27.2`、`msw@2.12.7`）。
  - 新增 `pnpm-workspace.yaml`（指定 `storeDir: ./.cache/pnpm-store` 与 `allowBuilds: { esbuild: true, msw: true }`）。
  - 在 `scripts/use-project-cache.ps1` 中补充 `PNPM_CONFIG_STORE_DIR` 指向 `.cache\pnpm-store`，并清理首轮误建的 `F:\.pnpm-store`。
  - 跑通前端依赖安装、代码生成、CI 类型检查、开发构建、单元测试与 Rust `cargo check`。
- **验证结果**：
  - `pnpm install` -> exit `0`（store 位于 `<project_root>\.cache\pnpm-store`，381.29 MB）
  - `pnpm generate-imports` -> exit `0`（发现并生成 15 个插件映射）
  - `pnpm typecheck:regression` -> exit `0`（与上游 `.github/workflows/check.yml` 门禁一致；注：`pnpm typecheck` 存在上游既有报错，exit `2`）
  - `pnpm build:development` -> exit `0`（`built in 16.37s`）
  - `pnpm test` -> exit `0`（`10 passed | 1 skipped (11)`，`63 passed | 26 skipped (89)`）
  - `cargo check`（`src-tauri`）-> exit `0`（`Finished dev profile in 4m 30s`；`.cache\cargo` 793.77 MB，`src-tauri\target` 1,711.44 MB）
  - 磁盘余量：`C:` 剩余 `42.89 GB`，`F:` 剩余 `405.83 GB`
- **Git Commit / Tag**：
  - Tag：`checkpoint/02-base-build-verified`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/01-workspace-bootstrap
  ```

---

## Entry #5 — 2026-11-28 03:11 (+08:00) | 实现嵌入式 `sing-box` 网络隔离网关 (`services/net-gateway`)

- **操作内容**：
  - 在 `.gitignore` 追加 `/services/net-gateway/bin/`。
  - 新增 `services/net-gateway/` Go 模块（嵌入 `github.com/sagernet/sing-box v1.14.5`）：
    - `internal/model/types.go`：统一节点、订阅配额、3-Way Diff、体检画像、Profile 绑定/热切/熔断与 SSE 事件模型。
    - `internal/subscription/`：`ComputeNodeUID` 确定性节点指纹（忽略节点重命名）、多格式解析（Sing-box JSON / SIP008 / Clash YAML / Base64 & 明文 URI 含 VLESS/VMess/Trojan/SS/Hysteria2/TUIC/SOCKS5/HTTP/WireGuard）、`Subscription-Userinfo` 解析与 3-Way Diff（保留已绑定失效节点为 `orphaned`）。
    - `internal/router/`：每 Profile 独立 `*box.Box`（独立 `127.0.0.1:<port>` + 随机账密 + 专属远程 DoH DNS + 无 `direct` 尾规则 `block` Fail-Closed）、原生 `detour` 链式落地、同端口凭据零中断热切 `HotSwitch` 与熔断 `TripCircuit`/`ResetCircuit`。
    - `internal/probe/`：经由节点自身隔离隧道执行 GeoIP 出口画像探测与 SOCKS5 `UDP ASSOCIATE` 能力检测。
    - `internal/guard/`：运行期出口 IP/国家漂移守卫与毫秒级 Fail-Closed 自动熔断 + SSE `EventHub` 广播。
    - `internal/api/` & `cmd/gateway/main.go`：Bearer Token 恒定时间鉴权 HTTP RPC 与 `/v1/events/stream` SSE 接口。
  - 新增 `scripts/build-net-gateway.ps1`（`CGO_ENABLED=0`，tags: `with_quic,with_utls,with_wireguard`）。
- **验证结果（仅编译检查；按用户要求，运行时测试与验证待统一获批后执行）**：
  - `go mod tidy` -> exit `0`
  - `.\scripts\build-net-gateway.ps1` -> exit `0`（生成 `services/net-gateway/bin/mz-net-gateway.exe`，`37.67 MB`）
  - 5 个测试包（`subscription`、`router`、`probe`、`guard`、`api`）`go test -c` 编译通过 -> exit `0`
  - `.cache\go-mod`: `2,652.01 MB`；`.cache\go-build`: `1,135.77 MB`；`C:` 剩余 `42.43 GB`、`F:` 剩余 `402 GB`
- **Git Commit / Tag**：
  - Tag：`checkpoint/03-net-gateway-core`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/02-base-build-verified
  git clean -fd services/net-gateway scripts/build-net-gateway.ps1
  ```

---

## Entry #6 — 2026-11-28 03:21 (+08:00) | 完成 Rust 订阅存储、每 Profile DEK 加密、画像校验与 `NetGatewayManager` 集成

- **操作内容**：
  - `src-tauri/crates/business/`：
    - `Cargo.toml` 新增 `aes-gcm = "0.10"`、`hmac = "0.12"`、`rand = "0.9"`。
    - 新增迁移 `migrations/20261128000001_subscriptions_and_gateway.sql`（`subscriptions`、`proxy_nodes`、`profile_network_bindings`、`profile_security_keys` 及索引）。
    - 新增 `services/profile_security.rs`（DPAPI 包裹每 Profile 独立 DEK + AES-256-GCM 加密 `profile_seed` + `HMAC-SHA256` 特征噪声密钥派生 + 内存上限策略）。
    - 新增 `services/persona_consistency.rs`（OS ↔ UA ↔ `platform` ↔ WebGL Renderer ↔ 屏幕几何 ↔ 时区/语言 跨维度强校验）。
    - 新增 `services/subscriptions.rs`（订阅 CRUD、节点池管理、3-Way Diff 保留已绑定失效节点为 `orphaned`、同节点/同出口 IP 独占碰撞检查）。
  - `src-tauri/src/`：
    - 新增 `services/net_gateway/`（`types.rs`、`client.rs`、`mod.rs`）：受管启动 `mz-net-gateway.exe`、Bearer Token 鉴权 RPC、后台 SSE 事件监听并转发 Tauri `"net-gateway://event"`。
    - 在 `app/context.rs`、`app/setup.rs`、`app/lifecycle.rs` 注册受管启动与优雅退出。
    - 在 `services/environment/launch_runtime/mod.rs` 与 `services/environment/kernel/runtime_bridge.rs` 接入每环境 DEK 初始化、订阅/链式节点独占校验、启动前 `net-gateway` Fail-Closed 绑定与停止自动解绑。
    - 新增 `commands/net_gateway.rs` 并注册 18 个 Tauri IPC 命令到 `commands.rs`。
- **验证结果（仅编译检查；按用户要求，运行时测试待统一获批后执行）**：
  - `cargo check` -> exit `0`
  - `cargo test --no-run --lib` -> exit `0`
  - `cargo test --no-run -p business` -> exit `0`
  - `cargo test --no-run -p runtime` -> exit `0`
- **Git Commit / Tag**：
  - Tag：`checkpoint/04-rust-gateway-and-db`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/03-net-gateway-core
  ```

---

## Entry #7 — 2026-11-28 03:26 (+08:00) | 完成 OS / 进程 / 隐性状态强隔离加固与内核原子回滚

- **操作内容**：
  - `src-tauri/crates/runtime/src/services/environment/kernel/`：
    - 新增 `isolation.rs`：定义跨平台 `ProcessIsolator` Trait，为 `JobManager` 实现该 Trait；实现 `prepare_isolated_profile_dirs`（`tmp/`、`crashpad/`、`shader-cache/`）、`apply_process_env_isolation`（净化宿主机 `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` 及小写变体，并重定向 `TEMP`/`TMP`/`TMPDIR`/`CRASHPAD_DB_PATH`/`XDG_CACHE_HOME`）与 `cleanup_isolated_tmp`。
    - 升级 `job.rs`：`JobHandle::create_with_memory_limit` 支持设置 `JOB_OBJECT_LIMIT_JOB_MEMORY` 配额；`JobManager::create_and_assign_with_options` 在 Chromium 与 Camoufox 进程拉起后均绑定隔离配额。
    - 改造 `launcher.rs` 与 `gecko.rs`：在拉起 Chromium / Firefox (Camoufox) 前强制净化代理环境变量与隔离临时目录，并在 Chromium 退出监听后自动清理 `tmp/`。
    - 在 `types.rs`、`infrastructure/runtime/api.rs` 与 `services/environment/kernel/runtime_bridge.rs` 贯通 `memory_limit_mb`（从 `profile_security_keys` 读取并透传至启动请求）。
  - `src-tauri/src/services/environment/kernel/`：
    - 新增 `atomic_swap.rs`（`AtomicKernelPaths`）：实现 `.pending/` 预解压、`promote_pending` 原子替换、`rollback_to_old` 秒级回滚与 `cleanup_old`。
- **验证结果（仅编译检查；按用户要求，运行时测试待统一获批后执行）**：
  - `cargo check` -> exit `0`
  - `cargo test --no-run --lib` -> exit `0`
  - `cargo test --no-run -p business` -> exit `0`
  - `cargo test --no-run -p runtime` -> exit `0`
- **Git Commit / Tag**：
  - Tag：`checkpoint/05-os-isolation-hardening`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/04-rust-gateway-and-db
  ```


---

## Entry #8 — 2026-11-28 03:31 (+08:00) | 完成前端订阅池 / 链式网关绑定 UI、异常漂移告警与统一验证脚本

- **操作内容**：
  - `src/lib/net-gateway.ts`：封装全部 18 个 `net_gateway` IPC 命令与 TypeScript 类型定义。
  - `src/App.tsx`：接入 `"net-gateway://event"` 全局事件监听（以 `'__TAURI_INTERNALS__' in window` 守卫非 Tauri 环境），当出口 IP 漂移、国家变更或连续探针失败触发熔断时，弹出 `sonner` toast 告警并提供「重置熔断」动作按钮。
  - `plugins/pages/proxy-center/src/`：新增 `subscriptions/subscription-page.tsx`（订阅源管理、手工节点 URI 导入、3-Way Diff 同步预览、GeoIP / UDP NAT 类型与延迟探测），并在 `components/proxy-header.tsx` 与 `index.tsx` 注册「订阅池 / sing-box」入口与 `/proxy/subscriptions` 路由。
  - `plugins/pages/environment-manager/src/components/`：新增 `environment-gateway-binding-panel.tsx` 并在 `environment-select-proxy-dialog.tsx` 增加第 3 个「订阅 / 链式网关」Tab，支持 `direct_node` / `chain` 绑定、单环境独占出口 IP（`enforce_unique_ip`）、出口 IP / 国家漂移熔断策略（`block_on_ip_change` / `block_on_country_change`）、Job Object 内存上限（`memory_limit_mb`）及运行中热点切换（`hotSwitchProfileNode`）。
  - `scripts/verify-all.ps1`：编写 Go `sing-box` 单元测试、Live 网关进程（`/health`、`POST /api/v1/subscriptions/parse`、`/api/v1/router/apply`）冒烟校验、Rust（`business`/`runtime`/`lib`）测试及前端（`vitest`）一键全量验证脚本。
  - `tsconfig.regression.json`：将新增的 TS/TSX 文件纳入 CI 类型检查列表。
- **验证结果（仅构建 / 类型 / 语法解析检查；按用户要求，运行时与单元测试待统一获批后执行）**：
  - `pnpm generate-imports` -> 15 plugins, exit `0`
  - `pnpm typecheck:regression` -> exit `0`
  - `pnpm build:development` -> `4228 modules transformed`, `✓ built in 37.45s`, exit `0`
  - PowerShell `[System.Management.Automation.Language.Parser]::ParseFile("<project_root>\scripts\verify-all.ps1")` -> `verify-all.ps1 Parse Errors: 0`, exit `0`
- **Git Commit / Tag**：
  - Tag：`checkpoint/06-ui-and-verify-harness`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/05-os-isolation-hardening
  ```

---

## Entry #9 — 2026-11-28 13:07 (+08:00) | 经用户同意执行全量验证并修复两项测试断言细节

- **用户授权**：用户通过交互选项批准执行 `scripts/verify-all.ps1` 完整验证（Go 单元测试 + Live Gateway 冒烟 + Rust 单元测试 + 前端 Vitest）。
- **验证过程中定位并修复的问题**：
  1. `services/net-gateway/internal/router/manager_test.go`：`sing-box` `http` 出站始终走 `CONNECT` 隧道转发，原 `startMockHTTPProxy` 仅在非 `CONNECT` 明文代理分支注入 `X-Proxy-Tag`，导致 `TestPerProfileIsolationHotSwitchAndFailClosed` 断言空头失败；改为统计各模拟代理实际收到的 `CONNECT` 命中次数并开启 `DisableKeepAlives: true`，精确验证 `prof-1` / `prof-2` 隔离、运行时热切换、错密拒绝与 Fail-Closed 熔断恢复。
  2. `src-tauri/crates/runtime/src/services/environment/kernel/isolation.rs`：Windows 下 `std::process::Command::get_envs()` 对环境变量键按大小写不敏感合并，`"HTTP_PROXY"` 与 `"http_proxy"` 的 `env_remove` 折叠在原有大小写键名下；更新 `env_isolation_strips_proxy_vars_and_redirects_temp` 预注入泄漏环境变量并在 `cfg!(windows)` 下按大小写不敏感查表断言 `Some(&None)`。
- **完整验证结果（`.\scripts\verify-all.ps1` -> `ALL VERIFICATION SUITES PASSED`, exit `0`）**：
  - Go `net-gateway`（`go test -v -tags "with_quic,with_utls,with_wireguard" ./...`）：
    - `internal/api`（2 passed）、`internal/guard`（1 passed）、`internal/probe`（2 passed）、`internal/router`（2 passed）、`internal/subscription`（4 passed）全部通过。
  - 网关二进制重编译与 Live 冒烟：
    - `services/net-gateway/bin/mz-net-gateway.exe`（`37.67 MB`）启动就绪，未授权访问 `/v1/health` 返回 `401`，授权 `/v1/health` 返回 `sing-box 1.14.5`，`/v1/subscriptions/parse` 正常返回 `node_uid`，结束时干净回收进程。
  - Rust 单元测试：
    - `cargo test --lib`（`mz-browser`）：`145 passed; 0 failed; 2 ignored`（既有上游网络/Live 内核测试 `test_direct_ip_detection` 与 `live_kernel_round_trip`）
    - `cargo test -p business`：`46 passed; 0 failed; 0 ignored`
    - `cargo test -p runtime`：`51 passed; 0 failed; 0 ignored`
  - 前端 CI 门禁与测试：
    - `pnpm generate-imports` -> 15 plugins, exit `0`
    - `pnpm typecheck:regression` -> exit `0`
    - `pnpm build:development` -> `4228 modules transformed`, `built in 39.48s`
    - `vitest run` -> 测试文件 `10 passed | 1 skipped (11)`，测试用例 `63 passed | 26 skipped (89)`（跳过项为上游 `live-browser.test.ts`）
- **Git Commit / Tag**：
  - Tag：`checkpoint/07-verified-all`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/06-ui-and-verify-harness
  ```

---

## Entry #10 — 2026-11-28 18:40 (+08:00) | 优化上手体验：侧栏订阅池入口、弱化外部 Mihomo 告警与移除 Debug 空黑框

- **操作内容**：
  - `plugins/layouts/app-layout/src/components/app-sidebar.tsx`：
    - 在左侧「资源」导航组中新增 **「订阅池 / sing-box」**（`/proxy/subscriptions`）一级入口，并修正 `/proxy` 路由高亮判断避免与 `/proxy/subscriptions` 重叠高亮。
    - `/proxy` 上的外部 Mihomo 快捷角标仅在检测到外部 Mihomo 运行时展示（消除未运行 Clash 时的红色 `!` 误导性告警）；当内置 `sing-box` 隔离网关处于运行状态时，在「订阅池 / sing-box」旁显示绿色就绪徽标。
  - `plugins/pages/proxy-center/src/`（`components/proxy-table.tsx`、`components/proxy-header.tsx`、`i18n/resources.ts`、`index.tsx`）：
    - 将旧版 Clash 切页签文案调整为 `Mihomo (外部)`，突出右上角「订阅池 / sing-box」入口；外部 Mihomo 未连接时的空状态补充“可选兼容”说明并加入 **「前往内置 sing-box 订阅池」** 跳转按钮。
  - `plugins/pages/environment-manager/src/components/environment-select-proxy-dialog.tsx`：将 Tab 文案明确为 `Mihomo (外部)` 与 `订阅 / 链式网关 (sing-box)`，并在 Mihomo 空状态下提示直接切换至内置 `sing-box` Tab。
  - `src-tauri/src/main.rs`：将 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` 调整为 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`，消除 Windows Debug 双击运行时的空白黑色控制台窗口（所有日志已写入 `%LOCALAPPDATA%\MZBrowser\logs\mz_app.log`）。
  - `scripts/start-debug.vbs`：新增 Windows 无黑框一键调试启动器（检测并后台按需拉起 Vite `5173` 后无控制台启动 `mz-browser.exe`）。
- **验证结果**：
  - `pnpm typecheck:regression` -> exit `0`
  - `pnpm build:development` -> `4228 modules transformed`, `built in 41.98s`, exit `0`
  - `pnpm test` (`vitest run`) -> `10 passed | 1 skipped (11)` files，`63 passed | 26 skipped (89)` tests（跳过项为上游需真实浏览器的 `live-browser.test.ts`）
  - `cargo check` -> exit `0`
- **备注**：检查到用户桌面端 `mz-browser.exe` 正在运行（`UserMZRunning=1`），未强行覆盖构建；前端改动已通过 Vite HMR 生效，关闭当前桌面端并重新执行 `cargo build` 后 Debug 也不会再弹出黑框。
- **Git Commit / Tag**：
  - Tag：`checkpoint/08-onboarding-ux`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/07-verified-all
  ```

---

## Entry #11 — 2026-11-28 18:56 (+08:00) | 重编 GUI 子系统 Debug 二进制并加固网关 Job Object 回收

- **问题原因**：
  1. 上次验证时因用户仍运行着旧版窗口，`target/debug/mz-browser.exe`（`17:00:17` 构建）未被重新链接覆盖，仍为 Console 子系统，因此双击仍弹出黑色终端框。
  2. 用户关闭主窗口后，`mz-net-gateway.exe` 残留于后台（PID `980`、`37800`）。
- **操作内容**：
  - `src-tauri/src/services/net_gateway/mod.rs`：
    - 为 `mz-net-gateway.exe` 子进程新增 `GatewayJobGuard`（Windows Job Object + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）并设置 `kill_on_drop(true)`，确保主进程无论正常退出还是意外关闭，网关子进程均由内核自动立即回收。
  - 清理残留 `mz-net-gateway.exe`（PID `980`、`37800`）并重新构建更新 `src-tauri/target/debug/mz-browser.exe`。
- **验证结果**：
  - `cargo build --bin mz-browser` -> exit `0`（生成于 `2026/11/28 18:54:46`，大小 `57177088` bytes）
  - PE 头 `Subsystem` 字段校验 -> `PE_Subsystem=2`（`IMAGE_SUBSYSTEM_WINDOWS_GUI`）
  - `cargo test --lib` -> `145 passed; 0 failed; 2 ignored`（既有上游忽略项 `test_direct_ip_detection`、`live_kernel_round_trip`）
- **Git Commit / Tag**：
  - Tag：`checkpoint/09-gui-subsystem-and-gateway-job`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/08-onboarding-ux
  ```

---

## Entry #12 — 2026-11-28 19:12 (+08:00) | 扩展内置 Camoufox Firefox 多版本清单（159 / 158 / 156 / 152）

- **操作内容**：
  - 使用 HTTP Range 从官方 `daijro/camoufox` Releases 实测校验压缩包结构（确认 `camoufox.exe` 与 `xul.dll` 位于根目录）并提取 `xul.dll` 整文件 SHA-256 签名；通过既有 `v158.0.1-beta.41` 签名（`9300d7aedd09855626c64baa6daaa5d574ffb310dd044b91e2ca2800a75d8648`）自校验精确一致。
  - `src-tauri/crates/business/resources/default-browser-kernels.json`：保留精简版 `Firefox 158`（`mouzhai163/browser-kernel`，`is_latest: false`），新增以下 3 个官方 Camoufox Windows x64 版本：
    - `Firefox 159`（`159.0-beta.43`，`is_latest: true`，`file_size: 1327924520`）
    - `Firefox 156`（`156.0.1-beta.39`，`is_latest: false`，`file_size: 1311805112`）
    - `Firefox 152`（`152.0.4-beta.30`，`is_latest: false`，`file_size: 493141328`）
  - `src-tauri/crates/business/src/services/browser_kernels.rs`：更新单元测试 `imports_and_queries_the_bundled_catalog`，断言内置 4 个 `MZ_KERNEL_FIREFOX` 版本按预期顺序与有效下载地址、64 位签名正确入库。
- **验证结果**：
  - `cargo test -p business` -> `46 passed; 0 failed; 0 ignored`
  - `cargo test --lib` -> `145 passed; 0 failed; 2 ignored`（既有上游忽略项 `test_direct_ip_detection`、`live_kernel_round_trip`）
  - 检查 `mz-browser.exe` 当前处于运行锁定状态（`UserMZRunning=1`），保留用户调试现场（`RebuiltBinary=false`），待用户关闭当前窗口后执行 `cargo build --bin mz-browser` 即刻生效。
- **Git Commit / Tag**：
  - Tag：`checkpoint/10-camoufox-multi-versions`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/09-gui-subsystem-and-gateway-job
  ```

---

## Entry #13 — 2026-11-28 19:16 (+08:00) | 修复页面/弹窗滚动裁剪与滚动条低对比度不可见问题

- **问题原因**：
  1. `subscription-page.tsx` 外层容器使用 `flex flex-col h-[calc(100vh-50px)]`，而内部节点池卡片带有 `overflow-hidden` 且未锁定不收缩，在 Flex 布局下表格卡片被直接压扁裁剪（51 个节点仅露出前 2 条且无滚动条）。
  2. `AppLayout` 的 `<Outlet />` 包裹层缺少 `min-h-0 flex flex-col`，影响子页面 `h-full` 高度受限传参；`FormattedDialog` 缺少 `max-h-[90vh]` 与内容区 `overflow-y-auto`。
  3. 全局 `::-webkit-scrollbar-thumb` 与 `ScrollAreaThumb` 颜色均为接近白色的 `var(--border)`（`#ececec`），且 Radix `ScrollArea` 默认 `hover` 模式平时隐藏滑块，导致多处滚动条难以辨识。
- **操作内容**：
  - `plugins/pages/proxy-center/src/subscriptions/subscription-page.tsx`：外层改为 `h-full overflow-y-auto` 块级滚动布局，去除节点表格外层垂直 `overflow-hidden` 裁剪，并在节点列表顶部增加按名称/协议/地址/国家过滤的搜索框。
  - `plugins/layouts/app-layout/src/index.tsx`：为 `main` 与 `<Outlet />` 包裹容器补全 `min-h-0 flex flex-col`。
  - `src/components/formatted-dialog.tsx`：为 `DialogContent` 添加 `max-h-[90vh] flex flex-col`，为头部/底部栏加 `shrink-0`，为内容区加 `min-h-0 flex-1 overflow-y-auto`。
  - `src/components/ui/scroll-area.tsx`：默认开启 `type="auto"`、`overflow-hidden`，并将 `ScrollAreaThumb` 对比度提升为 `bg-foreground/25 hover:bg-foreground/45`。
  - `src/index.css`：将原生 `::-webkit-scrollbar` 调整为 `8px` 宽，滑块采用明显对比度颜色（亮色 `rgba(0,0,0,0.22)` / 暗色 `rgba(255,255,255,0.24)`）。
  - `src/components/ui/select.tsx`：将 `SelectContent` 最大高度限制为 `max-h-[min(320px,var(--radix-select-content-available-height))]`，防止节点过多时菜单顶出视口。
- **验证结果**：
  - `pnpm typecheck:regression` -> exit `0`
  - `pnpm build:development` -> `4228 modules transformed`, `built in 41.37s`, exit `0`
  - `vitest run` -> `10 passed | 1 skipped (11)` files，`63 passed | 26 skipped (89)` tests（跳过项为上游 `live-browser.test.ts`）
- **Git Commit / Tag**：
  - Tag：`checkpoint/11-scrollbar-and-overflow-fixes`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/10-camoufox-multi-versions
  ```

---

## Entry #14 — 2026-11-28 19:44 (+08:00) | 窗口自适应/滚动排版优化、RoxyBrowser 参数补齐与环境异常锁定机制

- **操作内容**：
  1. **窗口自适应与预留空间优化**：
     - `plugins/pages/create-window/src/components/create-window-content.tsx`：移除硬编码宽度，改为 `w-full max-w-[1440px] px-4 lg:px-6` + `min-h-0`；`WindowSummary` 改为响应式侧栏宽度（`lg:w-[300px] xl:w-[360px] 2xl:w-[400px]`），小屏下提供「预览面板」切换按钮。
     - `window-info-form.tsx`、`network-location-form.tsx`、`fingerprint-form.tsx`、`screen-hardware-form.tsx`：表单区统一适配 `grid-cols-1 xl:grid-cols-2` 与可换行 `flex-wrap` 分段控制器，解决窄窗口裁切。
     - `plugins/pages/environment-manager/src/components/environment-select-proxy-dialog.tsx`：抽屉宽度改为响应式 `w-[min(92vw,760px)] sm:max-w-[760px]`。
  2. **参考 RoxyBrowser 补齐窗口尺寸位置、安全扫端口与启动前保护参数**：
     - `plugins/pages/create-window/src/components/browser-behavior-form.tsx`、`window-summary.tsx`：接入并持久化 `windowSize`（custom / fullscreen）、`windowWidth`/`windowHeight`、`windowPosition`（四象限位置）、`scanWhitelist`（开启端口扫描保护时），以及 `preferenceSettings`（`stopOpenIfIpChanges`、`stopOpenIfCountryChanges`、`stopOpenIfNetworkUnavailable`、`deleteCacheBeforeLaunch`、`deleteCookiesBeforeLaunch`、`randomFingerprintOnLaunch`、`showSavePasswordPrompt`）。
  3. **环境异常启动前自动锁定与用户决策解锁**：
     - `src-tauri/crates/business/migrations/20261128000002_profile_launch_guard.sql`：新增 `profile_launch_guards` 表，持久化每个环境上次启动基线（出口 IP、国家、代理指纹、内核、关键指纹摘要哈希）与锁定状态。
     - `src-tauri/crates/business/src/services/launch_guard.rs` & `services.rs`：实现基线比对、异常检测与锁定（IP/国家漂移或核心指纹/代理/内核变化自动锁定），提供锁定查询、手动锁定与用户确认解锁接口及单元测试。
     - `src-tauri/src/services/environment/launch_runtime/kernel.rs`、`launch_runtime/mod.rs`：启动流程读取并执行 `deleteCacheBeforeLaunch`/`deleteCookiesBeforeLaunch`/`stopOpenIfNetworkUnavailable`，调用 `evaluate_and_lock_if_anomalous` 拦截异常启动并返回结构化 `MZ_ENV_LOCKED::<json>` 错误，启动成功后写回最新基线。
     - `src-tauri/src/commands/net_gateway.rs`、`commands.rs`、`src/lib/net-gateway.ts`：注册并导出 4 个启动守卫 IPC 命令（`get_environment_launch_guard`、`list_locked_environment_guards`、`unlock_environment_launch_guard`、`lock_environment_launch_guard`）。
     - `plugins/pages/environment-manager/src/`（`components/environment-anomaly-lock-dialog.tsx`、`stores/dialogs/dialog-store.ts`、`hooks/use-environment-operations.ts`、`components/environment-table-row.tsx`、`components/environment-list.tsx`）、`tsconfig.regression.json`：捕获 `MZ_ENV_LOCKED::` 弹出风险对比与决策弹窗（保持锁定 / 仅解锁 / 确认风险并解锁启动），环境列表展示 `已锁定` 状态徽标与手动锁定/解锁操作菜单。
- **验证结果**：
  - 前端（既有验证，未再改动前端代码）：`pnpm generate-imports`（15 plugins）、`pnpm typecheck:regression` -> exit `0`；`pnpm build:development` -> `4229 modules` (`32.45s`)；`vitest run` -> `10 passed | 1 skipped (11)` files，`63 passed | 26 skipped (89)` tests（跳过项为上游 `live-browser.test.ts`）。
  - Rust 单元测试（最新代码运行全部通过）：
    - `cargo test -p business` -> `48 passed; 0 failed; 0 ignored`（含 `launch_guard` 2 项新单元测试）
    - `cargo test -p runtime` -> `51 passed; 0 failed; 0 ignored`
    - `cargo test --lib`（`mz-browser`）-> `145 passed; 0 failed; 2 ignored`（既有上游忽略项 `test_direct_ip_detection`、`live_kernel_round_trip`）
  - 桌面端二进制构建：`cargo build --bin mz-browser` -> exit `0`（`2m 15s`，已重编 `src-tauri/target/debug/mz-browser.exe`，包含 `checkpoint/10` 多版本 Camoufox 清单与本次异常锁/RoxyBrowser 启动策略后端）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/12-responsive-roxy-params-and-anomaly-lock`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/11-scrollbar-and-overflow-fixes
  ```

---

## Entry #15 — 2026-11-28 21:45 (+08:00) | 归档 `mz-browser-v1` 并基于 `fury-antidetect-browser v0.7.3` 完成 Windows 基线校验

- **操作内容**：
  1. 在 `HEAD`（`2f1f9fe` / `checkpoint/12-responsive-roxy-params-and-anomaly-lock`）创建 `archive/mz-browser-v1` 分支与同名带注释 Tag，完整留存旧版 `mz-browser` 代码。
  2. 添加 `fury` 远程并浅克隆 `v0.7.3`（`fe3f472`），将 `main` 工作区重构切换至 `fury-antidetect-browser v0.7.3`，同时恢复并保留 `services/net-gateway/`（含预编 `bin/mz-net-gateway.exe` `39,499,264` bytes）、`docs/operation-log.md`、`docs/design-doc.md`、`scripts/use-project-cache.ps1`（补充 `npm_config_cache` 隔离）与 `.nvmrc`。
  3. 更新 `.gitignore` 显式忽略 `.cache/`、网关二进制与 Tauri sidecar 产物；构建并暂存 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`。
  4. 修复 6 处上游测试在 Windows / 并发测试环境下的平台与竞态假阳/失败（仅限测试代码）：
     - `agent/src/dock.rs`：路径分隔符统一归一化为 `/` 后再比较 macOS `.app` 路径列表。
     - `agent/src/install_core.rs`：兼容 Windows 下非可执行假二进制在 `probe_version` 时直接返回无法拉起进程错误。
     - `agent/src/ipc.rs`：`quitting_the_shell_waits_for_open_profiles` 在 `#[cfg(windows)]` 使用 `cmd /C ping -n 2 127.0.0.1 >nul` 替代 Unix `sleep 1`；`a_launch_in_flight_refuses_a_second_one` 使用 `std::env::current_exe()` 替代 `/usr/bin/true`。
     - `agent/src/relay.rs`：`with_no_proxy_a_name_that_resolves_here_is_refused` 当系统 DNS 不支持 `127.1` 简写（Windows `WSAHOST_NOT_FOUND`）时优雅跳过。
     - `agent/src/main.rs`：`a_core_path_that_does_not_exist_does_not_block_the_search` 补齐 `ENV.lock()`，消除并发测试清空 `FURY_CORE` 的竞态。
- **验证结果**：
  - `cargo test -p fury-shared` -> `131 passed; 0 failed; 0 ignored` (`58.50s`)
  - `cargo test -p fury-platform` -> `16 passed; 0 failed; 0 ignored` (`0.21s`)
  - `cargo test -p fury-agent` -> `294 passed; 0 failed; 2 ignored` (`24.90s`)
  - `cargo build -p fury-agent` (`47.60s`) & `cargo check -p fury-desktop` (`1m 55s`) -> exit `0`
  - `desktop/` 前端：`npm ci` + `npm run build`（`tsc --noEmit && vite build` -> `109 modules`, `2.12s`, exit `0`）
- **Git Commit / Tag**：
  - Tag：`checkpoint/13-fury-v073-base-verified`
- **回退命令**：
  ```powershell
  git reset --hard archive/mz-browser-v1
  ```

---

## Entry #16 — 2026-11-28 22:07 (+08:00) | 完成多内核引擎、`sing-box` 网关策略与启动前异常锁后端及桌面桥接

- **操作内容**：
  1. **Go `sing-box` 隔离网关策略扩展**（`services/net-gateway/`）：
     - 在 `internal/model/types.go`、`internal/router/{builder.go, manager.go}` 为 `BindRequest` / `SwitchRequest` 新增 `RoutingPolicy`（默认 `strict_global` 全 Fail-Closed 无直连兜底；可选 `bypass_cn` 利用 `geosite:cn` / `geoip:cn`；可选 `custom_bypass` 域名直连白名单）与 `BypassDomains`，并在 `HotSwitch` 同步保留路由策略。
     - 新增单元测试 `TestRoutingPoliciesStrictBypassCNAndCustomBypass`，重编零弹窗网关可执行文件 `services/net-gateway/bin/mz-net-gateway.exe`（`56,557,056` bytes）。
  2. **Rust `fury-agent` 核心模块建设**（`agent/Cargo.toml`、`agent/src/`）：
     - `kernels.rs`：内置 Fury Chromium `158`/`157` 与 Camoufox `159`/`158`/`156`/`152` 清单及 SHA-256 校验，支持 `tar.xz` / `zip` / 本地目录导入与进度回报，并在 CLI 新增 `install-kernel`、`kernels`。
     - `gecko_launcher.rs`：按 1024 字符切分 `CAMOU_CONFIG_1..N` 注入 Camoufox，生成隔离 `firefox-profile/user.js` 强绑定本地代理端口并禁用直连兜底、WebRTC 泄露及扩展弹窗。
     - `net_gateway.rs`：通过 Windows `CREATE_NO_WINDOW` + Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) 托管 `mz-net-gateway.exe`（随机 256-bit Bearer 令牌 + `.no_proxy()` 直连控制口），支持将 Fury 静态代理转换为 `sing-box` `outbound` 实现链式双跳。
     - `launch_guard.rs`：记录 SQLite 启动基线（出口 IP、国家、时区、内核 ID、代理绑定与指纹摘要哈希），启动前检测到漂移即自动加锁并以 `err.envLocked` 返回结构化差异 JSON。
     - `store.rs` & `ipc.rs`：新增 4 张 SQLite 表（`subscriptions`、`subscription_nodes`、`profile_gateway_bindings`、`profile_launch_guards`）及 26 个 RPC 方法，实现订阅三路 diff（绑定节点自动保留孤立标记）、严格单窗一 IP 互斥锁、网关熔断与多内核启停生命周期，并将 `"status"` 的 `"core"` 探针与 `kernels::resolve_for_launch(None)` 对齐。
  3. **Tauri 桌面端桥接与 Windows CRLF 测试修复**（`desktop/src-tauri/`、`desktop/scripts/sidecar.mjs`）：
     - 在 `commands.rs` 与 `agent.rs` 暴露全部 26 个新命令及 `kernel_id` 字段，`main.rs` 启用 `windows_subsystem = "windows"`，`sidecar.mjs` 同步打包 `mz-net-gateway.exe`。
     - 修复 `assistants.rs::the_skill_is_the_one_the_server_sends` 在 Windows CRLF 检出下的换行断言。
- **验证结果**：
  - `go test -v -tags "with_quic,with_utls,with_wireguard" ./...`（`services/net-gateway`）-> 全部 5 包 12 项测试通过（`internal/api` 2/2、`internal/guard` 1/1、`internal/probe` 2/2、`internal/router` 3/3、`internal/subscription` 4/4）
  - `cargo test -p fury-shared` -> `131 passed; 0 failed`
  - `cargo test -p fury-platform` -> `16 passed; 0 failed`
  - `cargo test -p fury-agent` -> `300 passed; 0 failed; 2 ignored`
  - `cargo test -p fury-desktop` -> `43 passed; 0 failed`
- **Git Commit / Tag**：
  - Tag：`checkpoint/14-fury-multikernel-gateway-backend`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/13-fury-v073-base-verified
  ```

---

## Entry #17 — 2026-11-28 22:32 (+08:00) | 完成多内核/网关全中文界面、Release 构建、默认 Chrome 158 预装与全链路冒烟验证

- **操作内容**：
  1. **前端接口、响应式样式与国际化**（`desktop/src/`）：
     - `api.ts`：为 `Profile` 增加 `kernel_id?: string | null`，新增全部 26 个 Tauri camelCase 命令封装及完整 TypeScript 类型定义。
     - `i18nPro.ts` & `styles.css`：新增中英双语词典 `useProI18n`，统一补充 8px 高对比滚动条、响应式网格卡片及可滚动弹窗容器。
     - 新建三大核心视图与弹窗：`SubscriptionsView.tsx`（`sing-box` 网关启停/Fail-Closed 状态、订阅池增删改同步、静态 URI 导入、单条与批量测速体检、孤立节点标记）、`KernelsView.tsx`（Fury Chromium 158/157 + Camoufox 159/158/156/152 管理、下载进度轮询、SHA-256 展示、本地目录/压缩包导入与卸载）、`AnomalyLockDialog.tsx`（基线/快照差异对比表与「保持锁定 / 仅解锁 / 解锁并启动」三项决策）。
     - 改造 `Sidebar.tsx`、`ProfileDialog.tsx`、`ProfileTable.tsx` 与 `App.tsx`：接入「订阅池 / 网关」与「多内核中心」导航、窗口内核下拉框、代理第 3 模式（单跳/链式双跳 + `strict_global` / `bypass_cn` / `custom_bypass` + 严格一窗一 IP 防关联锁 + 防漂移开关）、列表内核列/锁定徽章/`err.envLocked` 拦截与手自解锁。
  2. **冒烟测试发现的后端序列化修复**（`agent/src/store.rs`）：
     - 为 `ProfileGatewayBindingRow.updated_at` 补充 `#[serde(default)]`，修复前端不传 `updated_at` 时 `profiles.gatewayBindingSet` 报 `missing field updated_at` 的反序列化缺陷，并复跑 `cargo test -p fury-agent` 与重编 `fury-agent.exe`。
  3. **Release 打包、零弹窗启动脚本与默认内核预装**：
     - 完成 Release 构建并校验零控制台窗口 PE 子系统：`target\release\fury-desktop.exe`（`22,220,800` bytes，`PE_SUBSYSTEM=2`）、`target\release\fury-agent.exe`（`22,628,864` bytes）、`target\release\mz-net-gateway.exe`（`56,557,056` bytes）。
     - 执行 `.\target\release\fury-agent.exe install-kernel fury-chromium-158` 自动下载、SHA-256（`8b47a53e413d15f63787852216ca0fa14ca46197ea12100ecdadb09dac27b8a6`）校验并预装 Chrome 158 主核至 `%APPDATA%\Fury\kernels\fury-chromium-158\Fury\chrome.exe`。
     - 新建零弹窗桌面一键启动脚本 `scripts/start-fury.vbs`。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）-> `113 modules transformed`, built in `3.20s`, exit `0`
  - `cargo test -p fury-agent`（修复 `updated_at` 后重跑）-> `300 passed; 0 failed; 2 ignored` (`22.48s`)
  - 独立临时 `FURY_HOME` 实机命名管道 E2E 冒烟测试 -> exit `0`：`status`、`personas.list` (`34`)、`kernels.list` (`6`)、`gateway.start` (`PORT=50914`, `running=True`)、`subscriptions.importUris` (`IMPORTED=2`, `uri-list`)、`profiles.upsert` (`camoufox-159`)、`profiles.gatewayBindingSet` (`BIND_SAVED=True`)、`profiles.gatewayBindingGet` (`direct_node`, `strict_global`)、`profiles.launchGuardLock` / `Unlock` 全通过，代理与 `fury-agent` 退出后 `LEFTOVER_PROCESSES=0`（Job Object 自动回收）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/15-fury-pro-complete`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/14-fury-multikernel-gateway-backend
  ```

---

## Entry #18 — 2026-11-28 22:55 (+08:00) | 修复 Release 版 `fury-desktop.exe` 未内嵌前端资源导致 `ERR_CONNECTION_REFUSED` 的问题

- **原因定位**：
  - 之前直接使用 `cargo build --release -p fury-desktop` 构建，未经过 Tauri CLI 开启 `custom-protocol` 内嵌前端资源，导致双击 `target\release\fury-desktop.exe` 时尝试访问 `http://localhost:5273` 并显示 `ERR_CONNECTION_REFUSED`。
- **修复与验证**：
  - 停止残留 `fury-desktop` 进程后执行 `Push-Location desktop; npx tauri build --no-bundle; Pop-Location`（自动触发 `node scripts/sidecar.mjs && npm run build` 并将 `desktop/dist` 生产资源内嵌进二进制）。
  - 校验更新后的 `target\release\fury-desktop.exe`：大小增至 `22,887,936` bytes，确认内嵌生产资源 `HAS_EMBEDDED_ASSETS=True`，且 `PE_SUBSYSTEM=2`（Windows GUI 零终端窗口）；同目录下 `fury-agent.exe`（`22,628,864` bytes）与 `mz-net-gateway.exe`（`56,557,056` bytes）完整就位。
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/15-fury-pro-complete
  ```

---

## Entry #19 — 2026-11-28 23:35 (+08:00) | 内核目录迁出 C 盘至项目目录、分类下拉多内核视图及 RoxyBrowser 参数扩展

- **操作内容**：
  1. **内核存储目录迁移至项目文件夹**（`agent/src/paths.rs`、`agent/src/kernels.rs`、`.gitignore`）：
     - 修改 `paths::kernels_dir()`：优先读取 `FURY_KERNELS_DIR`，隔离测试期间兼容 `FURY_HOME`，默认从工作区/可执行目录解析至 `<project_root>/kernels`（`<project_root>\kernels`），不再写入 C 盘 `AppData\Roaming\Fury\kernels`。
     - 将已预装的 Chrome 158 从 `%APPDATA%\Fury\kernels\fury-chromium-158` 迁移至 `<project_root>\kernels\fury-chromium-158`；在 `KernelInfo` 新增 `storage_dir` 字段，并在 `.gitignore` 忽略 `kernels/`。
  2. **多内核中心改为引擎分类 + 下拉选择 + 详情视图**（`desktop/src/components/KernelsView.tsx`、`desktop/src/i18nPro.ts`、`desktop/src/api.ts`）：
     - 将平铺网格重设计为「`Chromium 内核` / `Camoufox (Firefox) 内核`」分类分段切换 + 版本 `<Select>` 下拉框 + 选中内核详细状态面板（状态、版本号、体积、SHA-256、本地存放路径、绑定窗口数、下载/导入/卸载操作）及顶部存放路径展示。
  3. **参考 RoxyBrowser 补齐硬件指纹与启动行为参数**（`shared-rs/src/{overrides.rs, fingerprint.rs}`、`agent/src/{launcher.rs, gecko_launcher.rs, ipc.rs, main.rs, rekey.rs}`、`desktop/src/components/ProfileDialog.tsx`）：
     - `MachineOverrides` 新增并校验/应用：`audio`（noise/real）、`client_rects`（real/noise）、`webrtc`（`disable_non_proxied_udp`/`default_public_interface_only`/`default`/`disabled`）与自定义 `webrtc_public_ip`、`geo_permission` & `geo_accuracy`、`notifications_permission`、`media_devices`（麦/扬声器/摄像头数量）、`webgpu`（match_gpu/disabled）、`battery`（charging/level）。
     - 新增 `LaunchPrefs`：`window_mode`（default/maximized/custom）、`window_width`/`window_height`、`window_position`（四角/自定义坐标）、`restore_last_session`、`delete_cache_before_launch`、`delete_cookies_before_launch`、`disable_images`、`mute_audio`、`do_not_track`、`disable_save_password`、`headless`、`stop_on_ip_change`/`stop_on_country_change` 及过滤危险代理开关后的 `extra_args`，同时兼容 Chromium 与 Camoufox Gecko 启动。
- **验证结果**：
  - `cargo test -p fury-shared` -> `132 passed; 0 failed`（含 `roxy_overrides_and_launch_prefs_apply_cleanly_and_validate`）
  - `cargo test -p fury-agent` -> `302 passed; 0 failed; 2 ignored`（含 `kernels_dir_honors_explicit_env_and_avoids_appdata`、`launch_prefs_apply_window_media_flags_and_block_proxy_bypass_args`）
  - `cargo test -p fury-desktop` -> `43 passed; 0 failed`
  - `npx tauri build --no-bundle`（含 `vite build` `113 modules`）：生成 `target\release\fury-desktop.exe`（`22,985,728` bytes，`PE_SUBSYSTEM=2`，`HAS_EMBEDDED_ASSETS=True`）、`fury-agent.exe`（`22,821,376` bytes）、`mz-net-gateway.exe`（`56,557,056` bytes）。
  - `.\target\release\fury-agent.exe kernels` -> `fury-chromium-158` `installed: true`，路径确认为 `<project_root>\kernels\fury-chromium-158\Fury\chrome.exe`。
- **Git Commit / Tag**：
  - Tag：`checkpoint/16-project-kernels-and-roxy-params`
- **回退命令**：
  ```powershell
  git reset --hard 63b54fd
  ```

---

## Entry #20 — 2026-11-29 00:30 (+08:00) | 中文译文全量校对、Switch Bar 开关组件及全局排版重构

- **操作内容**：
  1. **全量排查并修正生硬机翻文案**（`desktop/src/i18n.ts`、`desktop/src/i18nPro.ts`）：
     - 将 `"人设"` -> `"设备机型"` / `"机型"` / `"机型配置"`、`"推导"` -> `"标准生成"`、`"占总体的 {pct}%"` / `"占真实机器的 {pct}%"` -> `"市场占比 {pct}%"`、`"机型设置"` -> `"指纹配置"`、`"高级"` -> `"高级与行为"`、`"将呈现的信息"` -> `"指纹实时预览"`、`"音频 {hz} Hz，已加噪"` -> `"{hz} Hz"` 等 18 组条目全部润色为自然专业中文，并缩短导航网关状态文案为 `"运行中"`。
     - 为所有新增 RoxyBrowser 与网关开关补充简洁双行标题及说明键（`dlg.gwStrictUniqueDesc`、`dlg.gwAntiDriftDesc`、`dlg.roxyRestoreSessionDesc` 等）。
  2. **修复全局 `input` 样式误伤并引入 Switch Bar 开关组件**（`desktop/src/components/Switch.tsx`、`desktop/src/styles.css`）：
     - 将 `styles.css` 中无差别 `input { width: 100%; }` 改为 `input:not([type="checkbox"]):not([type="radio"]), select, textarea`，并为 `input[type="checkbox"], input[type="radio"]` 指定固定 `15px × 15px`、`flex: none`，彻底消除复选框被拉伸与挤占文字的问题。
     - 新增 `Switch`（`role="switch"` / `aria-checked`）与 `SwitchRow` 组件及配套 `.proSwitch` / `.proSwitchGroup` / `.proSwitchGrid2` / `.proSwitchRow` 样式。
  3. **全面重构对话框与详情视图排版**（`desktop/src/styles.css`、`desktop/src/components/{ProfileDialog.tsx, KernelsView.tsx, SubscriptionsView.tsx, AnomalyLockDialog.tsx}`）：
     - 优化 `.modal` 响应式尺寸（`width: min(1060px, 95vw); height: min(760px, 92vh)`）、`.modalBody` 左右分栏比例（`minmax(0, 1fr) 320px`，`< 860px` 自动单栏堆叠）、`.proView` 独立纵向滚动、`.segmented` 自动换行，以及 `.proSection` / `.proFieldGrid2` / `.proFieldGrid3` / `.proSpecGrid` / `.proChipBar` 结构化卡片布局。
     - 在 `ProfileDialog.tsx`、`SubscriptionsView.tsx`、`KernelsView.tsx`、`AnomalyLockDialog.tsx` 中将原散乱复选框统一替换为 Switch Bar 并按功能区块重组排版。
- **验证结果**：
  - 译文残留检查（`Select-String -Path desktop\src\i18n.ts, desktop\src\i18nPro.ts -Pattern "人设|占总体的|推导"`）：仅余 3 处合法词根匹配（`"推导出所需的 ID"`、`"推导出的 ID 不符"`、`"为每个人设置"`），零异常译文残留。
  - `npm run build`（`tsc --noEmit && vite build`）：`✓ 114 modules transformed`，`dist/assets/index-ciVc0YdK.css`（`35.57 kB`）、`dist/assets/index-BCKrT5JD.js`（`2,418.97 kB`），耗时 `2.23s`。
  - `npx tauri build --no-bundle`：生成 `target\release\fury-desktop.exe`（`22,989,824` bytes，`PE_SUBSYSTEM=2`，`HAS_EMBEDDED_ASSETS=True`），同目录保有 `fury-agent.exe`（`22,821,376` bytes）与 `mz-net-gateway.exe`（`56,557,056` bytes）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/17-i18n-switches-and-layout-polish`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/16-project-kernels-and-roxy-params
  ```

---

## Entry #21 — 2026-11-29 02:20 (+08:00) | 客户端代理设置、sing-box 开机自启、无代理直连及 RoxyBrowser 对齐交互

- **操作内容**：
  1. **客户端自身网络与代理设置**（`agent/src/client_net.rs`、`agent/src/paths.rs`、`agent/Cargo.toml`、`agent/src/{kernels.rs,core_download.rs,geodb.rs,geoip.rs,ipc.rs}`、`desktop/src-tauri/{Cargo.toml,src/commands.rs,src/main.rs,src/update.rs,src/agent.rs}`、`desktop/src/components/Settings.tsx`）：
     - 新增 `ClientNetworkSettings`（持久化于 `data_dir()/client_network.json`），支持「跟随系统代理（读取 Windows `HKCU\...\Internet Settings` + `HTTP(S)_PROXY`）/ 直接连接 / 自定义 HTTP·HTTPS·SOCKS5 代理」、网络兼容模式（强制 HTTP/1.1）、默认 IP 查询渠道（`auto` / `ipwho.is` / `ipinfo.io` / `ip-api.com` / `ipapi.co` / 自定义）、客户端直连域名白名单、自动检测代理 IP 与 `gateway_auto_start` 开关。
     - `fury-agent` 内核/Core/GeoDB 下载、机场订阅拉取及非代理 IP 检测，连同 `fury-desktop` 的 `AppState.http` 热重载客户端，均统一遵循客户端网络设置（绕过 `localhost`/`127.0.0.1` 与白名单域名）。
     - 在「设置 -> 网络设置」完整复刻 RoxyBrowser 客户端网络面板：网络模式、兼容模式、检测本地网络（显示国旗/城市/IP/延迟）、检查系统代理（TCP 探活及延迟）、自动检测代理 IP、默认 IP 查询渠道与白名单。
  2. **嵌入式 `sing-box` 开机自启与可配置开关**（`agent/src/{main.rs,ipc.rs,net_gateway.rs}`、`desktop/src/App.tsx`、`desktop/src/components/{Settings.tsx,SubscriptionsView.tsx}`）：
     - `fury-agent serve` 启动及前端应用就绪时默认自动拉起 `mz-net-gateway`（`gateway_auto_start: true`），可在「设置 -> 网络设置」中通过 Switch 开关随时开启/关闭，并在设置页与「订阅池 / 网关」页提供手动启停控制（存在活跃网关窗口时阻止误停）及修复 `unbind_profile_if_running` 路径为 `/v1/profiles/{profile_id}/unbind`。
     - 将 `"Fail-Closed 无直连兜底"` 徽标更新为语义更直观的 `"防泄阻断（不回退直连）"` 并补充完整悬停说明。
  3. **允许无代理直连启动 + 全场景代理探测 + 窗口设置与 RoxyBrowser 对齐**（`desktop/src/components/{ProfileDialog.tsx,ProfileTable.tsx}`、`desktop/src/{App.tsx,api.ts,i18nPro.ts,styles.css}`）：
     - `ProfileDialog.tsx` 代理选项卡补齐「`不使用代理（本地直连）`」模式；在 `sing-box 网关` 未选定主节点时同样展示「允许无代理直连启动」开关且允许保存，不再被阻塞。
     - 新增 `gateway.probeBinding` IPC：在 `ProfileDialog` 四种代理模式（自定义、已有代理、sing-box 单跳/链式双跳、本地直连）均提供实时出口探测卡片（国旗/城市/IP/时区/ISP/UDP/延迟），并在选中已保存代理时支持按开关自动检测。
     - `ProfileTable.tsx` 与 `App.tsx` 新增 `编号` 列、每行代理检测按钮（同时支持普通代理、sing-box 网关单跳/链式及本地直连）、批量选择工具栏「批量检测代理 (N)」及顶部可点击出口胶囊（`Country/City (IP)`）。
     - `ProfileDialog.tsx` 对齐 RoxyBrowser 窗口配置逻辑：本地窗口支持所属项目归类、语言/界面语言/时区/地理位置支持「基于 IP 匹配 | 自定义」切换、Canvas/AudioContext/ClientRects/WebRTC/权限归入「指纹配置」分段开关、右侧预览区新增「随机新指纹」按钮与「代理与出口」摘要栏。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：`114 modules transformed`，`dist/assets/index-BAOo18HS.css`（`37.17 kB`）、`dist/assets/index-D64IVAWd.js`（`2,450.07 kB`），`3.00s` 通过。
  - `cargo test -p fury-shared` -> `132 passed; 0 failed`
  - `cargo test -p fury-agent` -> `306 passed; 0 failed; 2 ignored`（含 `client_net` 与 `geoip` 新增单测）
  - `cargo test -p fury-desktop` -> `43 passed; 0 failed`
  - `npx tauri build --no-bundle` -> 生成 `target\release\fury-desktop.exe`（`23,220,224` bytes，`PE_SUBSYSTEM=2`，`HAS_EMBEDDED_ASSETS=True`）、`target\release\fury-agent.exe`（`23,027,200` bytes），同目录保有 `mz-net-gateway.exe`（`56,557,056` bytes）。
  - 隔离环境实测 `fury-agent.exe serve` 自启冒烟：`AUTOSTART_SMOKE_MATCHES=1`，日志确认 `sing-box net-gateway ready port=49239` 与 `embedded sing-box gateway auto-started`。
- **Git Commit / Tag**：
  - Tag：`checkpoint/18-client-proxy-gateway-autostart-roxy-ux`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/17-i18n-switches-and-layout-polish
  ```

---

## Entry #22 — 2026-11-29 03:20 (+08:00) | 修复环境异常锁点击解锁无效与客户端本地/代理网络检测逻辑

- **问题根因与修复内容**：
  1. **修复环境异常锁（「仅解除锁定」与「确认风险，解锁并立即启动」无效）及弹窗表格排版**（`agent/src/{store.rs, ipc.rs, launch_guard.rs}`、`desktop/src-tauri/src/commands.rs`、`desktop/src/components/AnomalyLockDialog.tsx`）：
     - 原 `store.unlock_launch_guard()` 仅将 `locked` 置为 `0`，未清理 `profile_launch_guards` 中的旧基线字段及 `profile_gateway_bindings.expected_ip / expected_country`，导致解锁后再次启动时立即与旧基线冲突并重新自动加锁；同时桌面端 `commands::launch` 在本地模式下未将 `force` 透传至 `agent` 的 `profile.launch`。
     - 现 `unlock_launch_guard()` 在解锁时同步清空旧基线快照与网关绑定中的旧期望 IP/国家，使明确解锁后的首次启动直接生效并将新环境写入基线；`commands::launch` -> `profile.launch` -> `self.launch(..., force)` 全链路支持强制启动旁路与基线刷新。
     - 优化 `AnomalyLockDialog.tsx` 弹窗宽度与列宽约束（`minWidth: 170`、`whiteSpace: "nowrap"`、`wordBreak: "break-all"`），修复「检查项」单字竖排挤压问题。
  2. **分离「检测本地网络（强制直连）」与「检测代理网络（系统代理 / 自定义代理）」**（`agent/src/{client_net.rs, ipc.rs}`、`desktop/src-tauri/src/{commands.rs, main.rs}`、`desktop/src/{api.ts, i18nPro.ts, App.tsx, components/Settings.tsx}`）：
     - `check_local_network` 改为通过 `direct_only_settings` 强制走 `network_mode = "direct"`（`no_proxy()`），确保「检测本地网络」始终探测本机真实宽带直接出口。
     - 新增 `check_proxy_network`（IPC `settings.checkProxyNetwork` / Tauri 命令 `client_network_check_proxy`）：在「系统代理」下读取并验证系统代理端口连通性，并经由该代理探测真实出口 IP/归属地/延迟；在「自定义代理」下经由所配置的 HTTP/HTTPS/SOCKS5 代理完成 TCP 探活与真实出口探测；在「直接连接」模式下给出清晰引导与禁用保护。
     - 同步更新 `App.tsx` 顶部出口胶囊与 `Settings.tsx`「网络设置」卡片，按当前模式准确区分 `直连 · 归属地 (IP)` 与 `代理 · 归属地 (IP)`。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：`114 modules transformed`，`dist/assets/index-BAOo18HS.css`（`37.17 kB`）、`dist/assets/index-DrKItjsh.js`（`2,453.53 kB`），耗时 `3.27s`。
  - `cargo test -p fury-shared` -> `132 passed; 0 failed`
  - `cargo test -p fury-agent` -> `308 passed; 0 failed; 2 ignored`（含更新后的 `locks_on_ip_kernel_or_fingerprint_drift_until_unlocked` 与新增 `client_net` 单测 `direct_only_settings_forces_direct_mode_and_preserves_channel`、`check_proxy_network_rejects_direct_and_incomplete_custom`）
  - `cargo test -p fury-desktop` -> `43 passed; 0 failed`
  - `cargo build --release -p fury-agent` + `npx tauri build --no-bundle` -> 生成 `target\release\fury-agent.exe`（`23,057,920` bytes）与 `target\release\fury-desktop.exe`（`23,235,072` bytes）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/19-fix-unlock-and-client-network-checks`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/18-client-proxy-gateway-autostart-roxy-ux
  ```

---

## Entry #23 — 2026-11-29 16:28 (+08:00) | 订阅池页面主视图滚动扩宽及订阅/节点可编辑功能

- **操作内容**：
  1. **主面板高对比度滑动条与节点列表向下扩宽**（`desktop/src/styles.css`、`desktop/src/components/SubscriptionsView.tsx`）：
     - 为 `.proView` 增加 `.proView > * { flex-shrink: 0; }` 与 `scrollbar-gutter: stable`，并强化全局部件滚动条对比度与宽度（`10px` 轨道/滑块），避免节点表格被顶部卡片挤压至单行高度。
     - 为节点列表引入 `.proNodeTableWrap`（`min-height: 460px; max-height: 76vh`），拓宽搜索框宽度，增加顶部「收起添加/导入」按钮，在出口画像列显示时区；同时修复 `store.update_node_probe_results` 未回写 `status` 导致已测速节点仍显示「未体检」的问题（后端置为 `healthy` / `failed` + 前端兼容旧记录显示）。
  2. **已有订阅源与已有代理节点就地编辑**（`agent/src/{store.rs, ipc.rs}`、`desktop/src-tauri/src/{commands.rs, main.rs}`、`desktop/src/{api.ts, i18nPro.ts, components/SubscriptionsView.tsx}`）：
     - 新增 `Store::update_subscription_node`、IPC `subscriptions.updateNode`、Tauri 命令 `subscription_update_node` 及 TS `api.subscriptionUpdateNode`（支持结构化字段修改、粘贴新 URI 原位替换以及直接编辑 `sing-box` `outbound_json`，保留原节点 ID 以维持环境网关绑定不断裂）。
     - 订阅列表项展示自动同步间隔与 URL 预览，并新增 `EditSubscriptionModal`（「仅保存」 / 「保存并同步」）；节点表格每行新增编辑按钮与 `EditNodeModal`（名称、服务器、端口、用户名/密码/UUID/SNI、单行 URI 原位替换、可折叠出站 JSON 编辑及「保存修改」 / 「保存并体检」）。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：`114 modules transformed`，`dist/assets/index-BFnE23Cc.css`（`37.41 kB`）、`dist/assets/index-Czx_JvPq.js`（`2,468.26 kB`），耗时 `4.03s`。
  - `cargo test -p fury-shared` -> `132 passed; 0 failed`
  - `cargo test -p fury-agent` -> `309 passed; 0 failed; 2 ignored`（含新增 `update_subscription_node_and_probe_status_preserve_bindings`）
  - `cargo test -p fury-desktop` -> `43 passed; 0 failed`
  - `cargo build --release -p fury-agent` + `npx tauri build --no-bundle` -> 生成 `target\release\fury-agent.exe`（`23,080,960` bytes）与 `target\release\fury-desktop.exe`（`23,255,040` bytes，`PE_SUBSYSTEM=2`，`HAS_EMBEDDED_ASSETS=True`）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/20-subscriptions-scroll-and-edit-ui`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/19-fix-unlock-and-client-network-checks
  ```

---

## Entry #24 — 2026-11-29 17:20 (+08:00) | 合并上游 Fury v0.7.3 → v0.7.5（跳过捐赠横幅）并实现绿色便携版原地自更新体系

- **操作内容**：
  1. **安全合并上游 Fury `v0.7.3 → v0.7.5`（跳过 `DonateBanner.tsx`）**（`Cargo.toml`、`desktop/package.json`、`agent/src/{browse.rs, mcp.rs, ipc.rs, personas.rs}`、`shared-rs/src/persona.rs`、`desktop/src/{i18n.ts, i18nPro.ts, locales/{it.ts,pl.ts,zhTW.ts}}`、`.upstream-fury-rev`）：
     - 合入上游 #58 MCP 网页自动化增强（Shadow DOM 表单读取、截图原尺寸坐标点击、`fury_press` / `fury_scroll` / `fury_upload`、输入替换与安全目录隔离）、macOS 虚拟机 `plausible_chip` 修复、繁中/意大利语/波兰语三语支持（`useProI18n()` 同步支持 `zh-TW`），并将工程版本升级至 `0.7.5`，通过 `.upstream-fury-rev` 记录已合入基线 `v0.7.5`（`aa5ed1104ffc990e0f51cc24c46026d605b83562`）。
     - 保留 `checkpoint/17` 润色后的简体中文译文，剔除上游 `DonateBanner.tsx` 捐赠横幅，并移除 `tauri-plugin-updater` 防止界面「更新」继续拉取并覆盖上游原版 Fury。
  2. **绿色便携版原地自更新器 + 只读上游追踪**（`desktop/src-tauri/Cargo.toml`、`desktop/src-tauri/tauri.conf.json`、`desktop/src-tauri/src/{main.rs, settings.rs, update.rs}`、`desktop/src/{api.ts, i18nPro.ts, components/Settings.tsx}`）：
     - 在 `settings.rs` 新增可持久化的独立更新源配置（`update_repo`、`update_manifest_url`、`update_pubkey`），未配置时 `check_update` 返回 `unconfigured` 而不再误弹窗提示原版更新。
     - 重写 `update.rs` 为**绿色便携版原地更新器**（新发行名 `prism-browser-pro`）：经由 `state.http()`（遵循客户端系统/自定义代理）拉取 `latest-portable.json` 与 `.zip`，强制校验 SHA-256 及可选 `minisign` 签名，使用 `zip` + `enclosed_name()` 拦截 Zip-Slip 路径穿越并解压至当前目录 `_update_staging`，安全停止 `fury-agent` / `mz-net-gateway` 后由隐藏脚本带备份回滚机制完成原地文件替换并自动重启。
     - 在「设置 → 关于」新增独立更新源配置、实时进度更新、**离线本地 `.zip` 便携包原地更新**，以及仅作提示的**上游 Fury 只读追踪**（`check_upstream_fury`）。
  3. **发布打包与上游同步脚本**（`scripts/build-portable-release.ps1`、`scripts/sync-upstream-fury.ps1`、`.github/workflows/release-portable.yml`、`.gitignore`）：
     - 一键打包三件套（`fury-desktop.exe`、`fury-agent.exe`、`mz-net-gateway.exe`）生成 `prism-browser-pro-<ver>-windows-x64-portable.zip` 与 `latest-portable.json`（已忽略 `dist-release/`）；新增按 `.upstream-fury-rev` 对比导出上游差异的 `sync-upstream-fury.ps1` 及 GitHub Actions 自动发布流水线 `release-portable.yml`。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：`117 modules transformed`，耗时 `3.09s`。
  - `cargo test -p fury-shared` -> `132 passed; 0 failed`
  - `cargo test -p fury-agent` -> `318 passed; 0 failed; 3 ignored`（含合入的上游 0.7.5 新增测试）
  - `cargo test -p fury-desktop` -> `46 passed; 0 failed`（含新增 `pro_version_comparison_orders_pro_revisions_above_base`、`portable_zip_verify_and_extract_validates_sha256_and_blocks_zip_slip`、`portable_minisign_verification_rejects_missing_or_invalid_signature`）
  - `cargo build --release -p fury-agent` + `npx tauri build --no-bundle` -> 生成 `target\release\fury-agent.exe`（`23,232,512` bytes）与 `target\release\fury-desktop.exe`（`21,879,296` bytes，`PE_SUBSYSTEM=2`，`HAS_EMBEDDED_ASSETS=True`）。
- **Git Commit / Tag**：
  - Tag：`checkpoint/21-upstream-v075-and-portable-updater`
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/20-subscriptions-scroll-and-edit-ui
  ```

---

## Entry #25 — 2026-11-29 18:18 (+08:00) | 公开仓库脱敏发布（别名 `prism`）、默认更新源预置与首版标签 `v0.7.5-pro.1`

- **操作内容**：
  1. **本地路径脱敏与锁文件对齐**（`docs/operation-log.md`、`docs/design-doc.md`、`agent/src/paths.rs`、`desktop/package-lock.json`）：
     - 清理所有历史台账、设计文档与单元测试中的本机盘符及用户目录路径，替换为 `<project_root>` / `%APPDATA%\Fury\kernels` / 系统临时目录；同步 `desktop/package-lock.json` 版本至 `0.7.5` 以确保 GitHub Actions `npm ci` 正常执行。
  2. **预置默认更新源与修正 CI 网关构建参数**（`desktop/src-tauri/src/update.rs`、`desktop/src/i18nPro.ts`、`scripts/build-portable-release.ps1`、`.github/workflows/release-portable.yml`）：
     - 在 `update.rs` 中将默认便携版更新源预置为 `losearchcode/prism-browser-pro`（仍可在「设置 → 关于」随时覆盖）。
     - 修正 `release-portable.yml` 与 `build-portable-release.ps1` 的 Go 构建参数为 `go-version-file: services/net-gateway/go.mod`、`-tags "with_quic,with_utls,with_wireguard"` 与入口 `.\cmd\gateway`。
  3. **独立远端别名与干净初始快照发布**：
     - 新增独立远端别名 `prism`（`https://github.com/losearchcode/prism-browser-pro.git`），不改动现有 `fury` 与 `upstream` 远端；
     - 在本地 `main` 保留完整开发历史的前提下，使用 GitHub 隐私邮箱 `losearchcode@users.noreply.github.com` 生成单次脱敏孤儿分支 `prism-publish` 推送至 `prism/main`，并推送首版标签 `v0.7.5-pro.1` 触发便携版 Release 自动构建。
- **验证结果**：
  - 全仓库隐私脱敏扫描（本机用户路径、盘符路径、个人邮箱、机场/代理及密钥关键字）：`PRIVACY_GREP_EXIT=1`（零命中）。
  - `npm run build`（`117` 模块，`3.34s`）、`cargo test -p fury-agent paths::tests`（`1 passed`）、`cargo test -p fury-desktop`（`46 passed; 0 failed`）全部通过。
- **Git Commit / Tag**：
  - 本地基线 Tag：`checkpoint/22-prism-public-release-ready`
  - 公开仓库发布 Tag：`v0.7.5-pro.1`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/21-upstream-v075-and-portable-updater
  ```

---

## Entry #26 — 2026-11-29 19:21 (+08:00) | 切换四段式版本号（`v0.7.5.1`）并打通编译期版本注入

- **操作内容**：
  1. **四段式版本规范与编译期注入**（`desktop/src-tauri/src/{update.rs, commands.rs}`）：
     - 前三位严格对齐已同步的上游 Fury 版本（`0.7.5`），第四位作为本分支修订序号（如 `0.7.5.1`、`0.7.5.2`）。
     - 新增 `update::current_version()` 并同步接入 `commands::shell_state`，编译时若传入 `PRISM_APP_VERSION` 则以该版本号为准（保留 `agent.rs` 与 `fury-agent` 的 `0.7.5` 握手比对不变），消除更新后界面版本号仍显示三段式导致重复弹出更新提示的问题。
     - 新增单元测试 `four_part_version_comparison_tracks_upstream_plus_local_revision`。
  2. **CI、打包脚本与 README 对齐**（`.github/workflows/release-portable.yml`、`scripts/build-portable-release.ps1`、`README.md`、`README.zh-CN.md`）：
     - CI 与本地便携包脚本在编译桌面端前自动导出 `PRISM_APP_VERSION`，并随代码一并推送新标签 `v0.7.5.1` 至 `prism` 触发首版正式四段式 Release 构建。
- **验证结果**：
  - `cargo test -p fury-desktop` 全部通过（含四段式版本比较测试）。
- **Git Commit / Tag**：
  - 公开仓库发布 Tag：`v0.7.5.1`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard checkpoint/22-prism-public-release-ready
  ```
