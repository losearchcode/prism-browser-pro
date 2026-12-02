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

---

## Entry #27 — 2026-11-29 19:58 (+08:00) | Roxy 风格图形化网络状态列 + 悬浮卡片 + ⋮ 操作菜单

- **操作内容**：
  1. **新增图标与多语言文案**（`desktop/src/components/Icon.tsx`、`desktop/src/i18nPro.ts`）：
     - 新增 `windows`、`apple`、`android`、`wifi`、`more` 五个内联 SVG 图标路径，零外部网络请求。
     - 在中英文词典中新增 `nc.*` 网络卡片与状态文案及 `row.more`（`更多操作` / `More actions`）。
  2. **Roxy 风格图形化网络列与悬浮详情卡**（新建 `desktop/src/components/NetworkChip.tsx`）：
     - 单元格改为单行紧凑图形排布：`[系统图标] --- [节点圆形状态钮] [快捷检测]`，彻底解决窄窗口下代理名称竖排换行问题。
     - 三种主要视觉状态：外部代理/网关正常（国旗圆标 + 绿点）、窗口网络本地直连/未配代理（虚线灰色 Wi-Fi；未允许直连时附琥珀色提醒点）、代理失败（红色地球 + 红点）。
     - 鼠标悬停或键盘聚焦弹出 320px `createPortal` 悬浮卡片，显示代理/网关名称、地址、出口 IP、国家、延迟、路由策略与完整错误详情，并提供检测、轮换 IP、编辑、网络详情快捷按钮；单击圆形节点直接进入代理编辑。
  3. **行操作精简与样式完善**（新建 `desktop/src/components/RowMenu.tsx`、更新 `desktop/src/components/ProfileTable.tsx`、`desktop/src/styles.css`）：
     - 行尾保留「打开/关闭/接管」主按钮与「编辑」图标按钮，将共享、锁定/解锁环境、扩展、克隆、检测网络、删除收进「⋮ 更多操作」Portal 下拉菜单。
     - 追加 `.netCol` / `.netChip` / `.netCard` / `.rowMenuPop` 样式并兼容 `prefers-reduced-motion`。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：零错误通过，共转换 `119 modules`（`3.13s`）。
  - 隐私扫描（`git grep -n -I -E` 检查本地用户路径）：`PRIVACY_EXIT=1`（零命中）。
  - 检测到用户当前正运行 `target\release\fury-desktop.exe`（PID `41724`），按规范未强制终止进程，跳过本地 Release 重新打包。
- **Git Commit**：
  - `checkpoint/23-roxy-style-network-chip`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #28 — 2026-11-30 01:23 (+08:00) | Roxy 三阶段管道数据流动画 + 全链路 Fail-Closed 防泄漏加固

- **操作内容**：
  1. **RoxyBrowser 三阶段图形化管道与数据流动效**（`desktop/src/components/NetworkChip.tsx`、`ProfileTable.tsx`、`ProfileDialog.tsx`、`App.tsx`、`Icon.tsx`、`i18nPro.ts`、`styles.css`）：
     - 将网络列升级为 `[窗口设置] ──▶ [代理通道] ──▶ [出口账号]` 三阶段管道。
     - 代理/网关正常时两条连线展示连续向右流动的绿色虚线与光点数据流（运行中加速高亮）；代理失败时显示红色静态断连线与阻断标；检测中显示琥珀色脉动流。
     - 三阶段各自支持独立鼠标悬停详情卡（窗口设置卡含 OS/内核/指纹/时区/WebRTC；代理卡含 Fail-Closed 策略标识/节点详情/错误/快捷动作；出口账号卡按需懒加载已保存登录凭据个数与摘要，零密码明文暴露且不请求外部 favicon），点击各阶段直达 `ProfileDialog` 对应 Tab（`General` / `Proxy` / `Logins`）。
  2. **全链路 Fail-Closed 防泄漏加固**（`agent/src/launcher.rs`、`gecko_launcher.rs`、`net_gateway.rs`、`relay.rs`、`webstore.rs`、`ipc.rs`）：
     - Chromium 启动清零 8 个系统代理环境变量，并拦截 `extra_args` 中的 `--proxy-pac-url` / `--proxy-auto-detect`。
     - Camoufox `user.js` 锁死 `network.proxy.failover_direct = false`、`network.proxy.failover_timeout = 0`、`network.http.http3.enabled = false`、`network.trr.mode = 5` 等防回退/防 DoH 旁路项。
     - `mz-net-gateway` 启动时清除宿主代理环境变量；`relay::via` 与 `webstore::fetch` 显式调用 `reqwest` `.no_proxy()`。
     - `Agent::launch` 严格拦截缺失主节点的网关绑定与已失效/已删除的 `proxy_id` 引用，即使 `allow_no_proxy` 为 `true` 也绝不静默降级直连。
- **验证结果**：
  - `cargo test -p fury-agent`：`319 passed; 0 failed; 3 ignored`（含新增单元测试 `broken_proxy_reference_refuses_launch_even_when_allow_no_proxy_is_true` 及启动参数/首选项强化断言）。
  - `npm run build`（`tsc --noEmit && vite build`）：零错误通过，转换 `119 modules`（`5.11s`）。
  - 隐私扫描（`git grep -n -I -E` 检查 `desktop/src` 与 `agent/src`）：`PRIVACY_EXIT=1`（零命中）。
  - 检测到 `fury-desktop.exe`（PID `16596`）与 `fury-agent.exe`（PID `29048`）正在运行，按规范未强制终止进程，跳过本地 Release 重编译。
- **Git Commit**：
  - `checkpoint/24-roxy-3stage-flow-and-fail-closed-hardening`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #29 — 2026-11-30 01:28 (+08:00) | 宿主机真实环境防泄露/防污染深度加固（死代理拒启 + DNS 封堵 + 独立 TEMP + WebRTC 无宿主机候选）

- **操作内容**：
  1. **静态外部代理失效 Fail-Closed 拒启**（`agent/src/ipc.rs`）：
     - 在 `Agent::launch` 中，当绑定了静态外部代理且非强制启动（`has_effective_proxy && !via_gateway && !force`）时，若启动前出口探测失败，不再打日志后以默认 `UTC / en-US` 继续启动浏览器，而是直接按 Fail-Closed 拒绝启动，避免代理失效或环境参数失配造成账号污染。
     - 新增单元测试 `dead_static_proxy_refuses_launch_fail_closed`。
  2. **Chromium 本地 DNS 阻断与独立临时目录**（`agent/src/launcher.rs`）：
     - 默认注入 `--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1`，并在 `extra_args` 中禁止覆盖 `--host-resolver-rules`，彻底阻止 Chromium 绕过本地 relay 向宿主机发起 OS 级 DNS 预解析或 STUN 解析。
     - 为每个环境在 `user_data_dir/tmp` 创建独立临时目录并覆盖 `TEMP` / `TMP`，防止写入系统盘用户目录导致真实用户名外泄或跨环境污染。
  3. **Camoufox (Gecko) WebRTC 宿主机 ICE 候选封堵**（`agent/src/gecko_launcher.rs`）：
     - 在 `user.js` 增加 `media.peerconnection.ice.default_address_only = true` 与 `media.peerconnection.ice.no_host = true`，即便显式开启 WebRTC 也绝不暴露宿主机局域网候选地址。
- **验证结果**：
  - `cargo test -p fury-agent`：**`320 passed; 0 failed; 3 ignored`**（`22.87s`，含新增 `dead_static_proxy_refuses_launch_fail_closed` 及 Chromium/Gecko 新断言）。
  - 隐私扫描（`git grep -n -I -E` 检查 `agent/src`）：`PRIVACY_EXIT=1`（零命中）。
  - 检测到 `fury-desktop.exe`（`16596`）、`fury-agent.exe`（`29048`）、`mz-net-gateway.exe`（`2940`）正在运行，按规范未强制结束进程，跳过本地 Release 重新打包。
- **Git Commit**：
  - `checkpoint/25-strict-host-env-and-dead-proxy-isolation`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #30 — 2026-11-30 02:12 (+08:00) | 严格仅在「运行+代理成功」触发数据流动效 + 代理池网关防挤与订阅筛选下拉栏优化

- **操作内容**：
  1. **三阶段连接动效与本地直连图标精确对齐**（`desktop/src/components/Icon.tsx`、`NetworkChip.tsx`、`styles.css`）：
     - 在 `Icon.tsx` 新增独立本地路由器信号图标 `router`，用于「窗口网络（本地直连）」及未配置代理态，彻底区分于代理地球/国旗。
     - 严格收紧连线条件：仅当 **`running && isProxied && status === "ok"`** 同时成立时，两条连接线才展示绿色数据流动效并高亮节点；代理失败显示红色地球 + 红点 + 红色断开虚线；其他所有情况（未打开实例、本地直连、未配代理、未检测、检测中）连线一律保持静默灰色虚线。
     - `netNode-direct` 取消硬边框并移除多余状态圆点，贴近 Roxy 第 2 行简洁外观。
  2. **代理池 / 嵌入式网关页排版优化**（`desktop/src/components/SubscriptionsView.tsx`、`i18nPro.ts`、`styles.css`）：
     - 将顶部「嵌入式 sing-box 隔离网关」卡片状态徽章精简为固定长度文本（`已启动` / `未启动`），把监听地址 `127.0.0.1:port` 下移至第二行详情栏，并新增 `.proGwHead`（宽屏 `flex-wrap: nowrap`）与 `.proGwActions`，避免点击开启网关后按钮被挤到下一行。
     - 「订阅列表 (N)」卡片右上角新增「收起订阅列表 / 展开订阅列表」切换按钮，折叠后可为下方节点池释放更大显示空间。
     - 将节点池底部的订阅源筛选平铺按钮改为 `<Select>` 下拉框，解决订阅源增多后横排拥挤的问题。
- **验证结果**：
  - `npm run build`（`tsc --noEmit && vite build`）：零错误通过，转换 `119 modules`（`3.53s`）。
  - 隐私扫描（`git grep -n -I -E` 检查 `desktop/src`）：`PRIVACY_EXIT=1`（零命中）。
  - `npx tauri build --no-bundle`（`PRISM_APP_VERSION=0.7.5.1`）：`TAURI_BUILD_EXIT=0`，成功生成最新 `target\release\fury-desktop.exe`（`21,889,536` 字节，`2026/11/30 02:11:21`）。
- **Git Commit**：
  - `checkpoint/26-roxy-flow-trigger-and-subscriptions-layout`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #31 — 2026-11-30 03:04 (+08:00) | 第一阶段安全加固（宿主机防泄露/防污染 #1、#2、#3、#4、#9）

- **操作内容**：
  1. **#1 团队环境包越界写入防护与原子解包**（`agent/src/bundle.rs`、`agent/src/paths.rs`）：
     - `validate_bundle_rel_path` 全量拦截路径遍历（`..`）、盘符/前缀（`C:\...`）、绝对根路径（`\...`）、Windows 保留设备名（`CON`/`PRN`/`NUL`/`COM1` 等）、冒号/ADS、非法尾缀空格/点，同时拦截 `tar` 内的符号链接/硬链接/特殊设备条目。
     - `unpack` 改为相邻 `.unpack-*` 暂存目录全量解包校验 + 同级重命名原子切换（失败保留原环境与同步状态），并在解包/打包阶段统一阻断重解析点与越界读出。
  2. **#2 启动页 URL 强制约束、`--` 开关终止符与 `extra_args` 白名单**（`agent/src/launcher.rs`、`gecko_launcher.rs`、`ipc.rs`、`main.rs`、`rekey.rs`）：
     - 统一经 `validate_http_start_url` 限制启动页为合法 `http(s)` URL（拒绝 `-`/`--`/`file://` 等输入），Chromium 将载体开关（`--fury-fp-*`、`--fury-oscrypt-*`）置于 `--` 之前、URL 置于 `--` 之后；Gecko 同样校验 URL 并加 `--` 终止符。
     - Chromium `extra_args` 改为规范化白名单 `validate_extra_arg`，未知开关一律在 `spawn()` 前拒绝（兼容旧 `build_args` 签名下仍自动剔除）。
  3. **#3 网关热切换与手动恢复先验后切**（`services/net-gateway/internal/router/{builder.go,manager.go}`、`guard/guard.go`、`api/{server.go,server_test.go}`）：
     - 新增 `StartEphemeralBindBox` + `validateCandidateRoute`，使 `HotSwitch` 与 `ResetCircuit` 在提交业务端口前先经独立临时实例探测并通过严格出口 IP/国家校验（开启校验但缺 `country_code`/`ip` 一律视为失败）。
     - 在 `ProfileInstance` 增加代际号 `gen` + `HotSwitchIfGen` / `ResetCircuitIfGen`，并发解绑或状态变化返回 `409 Conflict`，禁止过期探测复活已关闭环境；`guard.go` 同步补齐缺失国家码时的熔断条件并重编 `bin/mz-net-gateway.exe`。
  4. **#4 Camoufox 回环劫持与 HTTP/3 首选项修正**（`agent/src/gecko_launcher.rs`）：
     - 新增 `network.proxy.allow_hijacking_localhost = true`，并将 `network.http.http3.enabled` 修正为 Mozilla 真实首选项名 `network.http.http3.enable = false`。
  5. **#9 运行期临时目录迁出环境同步目录**（`agent/src/paths.rs`、`bundle.rs`、`launcher.rs`、`gecko_launcher.rs`、`ipc.rs`）：
     - 将 Chromium / Camoufox `TEMP`、`TMP` 迁至 `data_dir()/runtime-tmp/<profile_id>`（显式建目录与重解析点校验，失败即阻断启动），退出时清理并在 Agent 启动时清扫孤儿目录；`bundle` 打包 `SKIP_COMPONENTS` 与解包均排除历史 `tmp`。
- **验证结果**：
  - Go 网关全量测试（`go test -tags "with_quic,with_utls,with_wireguard" ./...`）：5 个包全部通过（含新增 7 阶段集成测试用例 `TestHotSwitchAndResetValidateBeforeCommitAndHandleConcurrentUnbind`），并重新生成 `services/net-gateway/bin/mz-net-gateway.exe`（`56,576,000` 字节）。
  - Rust 全量回归测试（`cargo test -p fury-agent -p fury-shared -p fury-platform -p fury-server -p fury-desktop`）：
    - `fury-agent`：`322 passed; 0 failed; 3 ignored`（`26.04s`）
    - `fury-desktop`：`47 passed; 0 failed`（`45.43s`）
    - `fury-platform`：`16 passed; 0 failed`（`0.21s`）
    - `fury-server`：`61 passed; 0 failed`（`1.81s`）
    - `fury-shared`：`132 passed; 0 failed`（`67.77s`）
  - 隐私扫描（`git grep -n -I -E` 检查 `agent/src` 与 `services/net-gateway`）：`PRIVACY_EXIT=1`（零命中）。
- **Git Commit**：
  - `checkpoint/27-phase1-host-isolation-p1-fixes`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #32 — 2026-11-30 10:18 (+08:00) | 第二阶段安全加固（内核完整性 #5、团队授权贯穿 #6、中继鉴权与会话回收 #8）

- **操作内容**：
  1. **#5 Camoufox 与 Chromium 内核全链路完整性校验**（`agent/src/kernels.rs`、`install_core.rs`、`bundle.rs`、`ipc.rs`、`desktop/src/components/KernelsView.tsx`、`api.ts`、`i18nPro.ts`）：
     - 将目录中 6 个内核（2 个 Fury Chromium + 4 个 Camoufox Gecko）全部升级为官方整包 SHA-256（`Sha256Target::Archive`），Gecko 内核保留 `expected_xul_sha256` 二次核验。
     - 安装/解包阶段生成带摘要自校验的 `.prism-kernel-integrity.json` 清单，覆盖主程序（`camoufox.exe`/`firefox.exe`/`Fury.exe`/`chrome.exe`）、动态库（`.dll`/`.exe`/`.so`/`.dylib`）与特权资源（`omni.ja`）；同时对 ZIP/tar.xz 解包施加路径穿越/Windows 保留名/符号链接/重解析点硬拦截。
     - 启动解析（`resolve_for_launch`）、`kernels.list` 与新增 `kernels.verify` 在每次启动与列出时均执行全目录哈希与越界扩展库扫描：主程序/依赖篡改、旁路注入未记录 `.dll`、清单篡改或无清单遗留安装均判定为不可启动候选（`corrupted` / `migration_required`），失败安装自动回滚保留 `.previous` 可用版本，UI 提供状态提示与「重新下载并修复」入口。
  2. **#6 团队授权（`LaunchRestrictions`）贯穿启动、运行期与退出清理**（`shared-rs/src/rbac.rs`、`desktop/src-tauri/src/commands.rs`、`desktop/src/{api.ts,App.tsx,components/Cookies.tsx}`、`agent/src/{gecko_launcher.rs,ipc.rs,unsynced.rs}`）：
     - 将 `LockGrant.restrictions` 强类型为 `LaunchRestrictions` 并在团队启动时通过 `profile.launch` 传入 Agent。
     - Agent 对团队启动实施 fail-closed 校验：缺少 `server`/`lock_token`/`inline` 拒绝（`err.teamLockRequired`），缺少 `restrictions` 拒绝（`err.restrictionsMissing`），受限角色携带 `cdp=true` 直接拒绝（`err.cdpDenied`）。
     - 将 `restrictions` 落入双内核：Chromium 延续 `--fury-lock-devtools`、`--fury-lock-data-export` 与调试端口阻断；Camoufox 通过 `user.js` 禁用 DevTools 策略、远程调试、密码保存、书签导出与 Firefox Sync/扩展安装；运行期 `profile.cookies.export`、`profile.pack`、`page.*` 及桌面端 `export_cookies`/UI 同步按授权拦截。
     - 在 `Agent::stop()` 中落实 `wipe_on_exit`：包上传成功后立即擦除本地未加密运行目录与 `.version` 标记；上传失败则保留本地恢复目录并写入 `.unsynced.json` 恢复标记。
  3. **#8 本地中继回环客户端鉴权与全生命周期会话回收**（`agent/Cargo.toml`、`agent/src/relay.rs`、`main.rs`、`ipc.rs`）：
     - 放弃会触发 Chromium 认证弹窗的 HTTP 407 方案，改用每环境独立 Windows Job Object（`AssignProcessToJobObject`）配合 `GetExtendedTcpTable`（`TCP_TABLE_OWNER_PID_CONNECTIONS`）对回环接入端 PID 进行核验（`RelayAuth::profile_only()`）；未绑定浏览器前及同机未授权进程/兄弟环境进程连接一律直接断口拒绝，不触及上游代理（`Via`/`loopback` 限于当前进程 PID）。
     - 以基于 `tokio::sync::watch` 的 `RelayHandle`（含 `shutdown()` 与 `revoke_active_sessions()`）替换游离 `tokio::spawn` 任务：监听循环与每个已建立的长连接/双向转发协程统一纳入取消域；在 `Agent::stop()`、`Running::drop`、`gateway.stop`、`gateway.tripProfile`、`profiles.gatewayBindingClear` 与 `profiles.gatewayHotSwitch` 时立即中断在途长连接、停止监听并终结所属浏览器 Job Object。
- **验证结果**：
  - Rust 5-crate 全量回归测试（`. .\scripts\use-project-cache.ps1; cargo test -p fury-agent -p fury-shared -p fury-platform -p fury-server -p fury-desktop`）：
    - `fury-agent`：`330 passed; 0 failed; 3 ignored`（`36.23s`，新增 8 项测试覆盖内核篡改/回滚/迁移、团队 `LaunchRestrictions` 启动拒止与 `wipe_on_exit` 成功/失败落盘、同机未授权拦截、兄弟 Job 隔离与长连接立即回收）
    - `fury-desktop`：`47 passed; 0 failed`（`54.32s`）
    - `fury-platform`：`16 passed; 0 failed`（`0.21s`）
    - `fury-server`：`61 passed; 0 failed`（`1.88s`）
    - `fury-shared`：`132 passed; 0 failed`（`74.39s`）
  - 桌面前端构建检查（`desktop`: `pnpm run build` / `tsc --noEmit && vite build`）：`119 modules` 编译通过，零错误（`5.37s`）。
  - 隐私扫描（`git grep -n -I -E` 检查 `agent/src`、`desktop/src`、`desktop/src-tauri/src`、`shared-rs/src`）：`PRIVACY_EXIT=1`（零命中）。
- **Git Commit**：
  - `checkpoint/28-phase2-kernel-rbac-relay-isolation`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #33 — 2026-11-30 10:56 (+08:00) | 第三阶段安全加固（#7 Windows WFP 系统级出站隔离、降权启动与双模式可见性）

- **操作内容**：
  1. **Windows 降权与载体句柄安全继承**（`platform-rs/Cargo.toml`、`platform-rs/src/{carrier.rs,perms.rs,process.rs}`）：
     - 在 `process.rs` 引入统一进程句柄 `ManagedChild`（兼容标准 `Child` 与 Win32 `Win32Child`，并补充 `Debug`/`try_wait`/`kill` 及 `ask_to_close` 适配）、当前/目标进程特权检查（`current_process_privilege` / `inspect_pid_privilege`）与 `spawn_unprivileged`。
     - 当 Agent 以管理员/高完整性权限运行时，`spawn_unprivileged` 通过 `CreateRestrictedToken(LUA_TOKEN | DISABLE_MAX_PRIVILEGE)`、`WinMediumLabelSid`（Medium 完整性等级）与 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` 仅显式继承 `Carrier` 配置/密钥管道句柄并以 `CreateProcessAsUserW` 拉起浏览器，防止继承高权限令牌。
  2. **Windows Filtering Platform（WFP）动态出站隔离策略**（`platform-rs/src/{wfp.rs,lib.rs}`）：
     - 新增 `probe_availability()` 与 `WfpPolicyManager`（`FwpmEngineOpen0` 动态会话 + 专用 SubLayer + `FWPM_LAYER_ALE_AUTH_CONNECT_V4/V6` 事务化规则），针对目标内核可执行路径下发出站全阻断，仅放行 `127.0.0.1:<relay_port>` 回环中继端口及已绑定兄弟环境回环端口，并在退出/释放时自动清理规则。
  3. **Agent 双模式编排与 Fail-Closed 启动保护**（`shared-rs/src/overrides.rs`、`agent/src/{client_net.rs,rekey.rs,launcher.rs,gecko_launcher.rs,relay.rs,ipc.rs}`）：
     - 在 `ClientNetworkSettings` 与环境级 `LaunchPrefs` 增加 `strict_system_isolation` 字段（默认 `false` 便携隔离模式，免提权；设为 `true` 开启严格 WFP 系统级出站隔离）。
     - Chromium 与 Camoufox 统一经 `fury_platform::spawn_unprivileged` 启动（剥离宿主机 `PROXY_ENV_VARS` 并安全传递临时目录与管道句柄）；在严格模式下，`Agent::launch` 于拉起浏览器前执行 `wfp.register_profile(...)`，若缺少 WFP 权限/初始化失败立即以 `err.wfpRequired` Fail-Closed 拒绝启动，同时在 `status` 与新增 `settings.systemIsolationStatus` RPC 中返回隔离模式、权限及活跃 WFP 环境计数，`WfpCleanupGuard` / `Agent::stop` / `Running::drop` 同步撤销规则。
  4. **桌面端 WFP 状态可视化与严格模式开关**（`desktop/src-tauri/src/{commands.rs,main.rs}`、`desktop/src/{api.ts,i18nPro.ts,components/Settings.tsx}`）：
     - 暴露并注册 `system_isolation_status` Tauri 命令与前端 `api.systemIsolationStatus()`；在设置页网络模块网关区块下方新增「系统级出站隔离（Windows WFP）」卡片，展示便携/严格状态徽章、当前进程特权说明、活跃 WFP 窗口数、受限原因与实时持久化开关。
- **验证结果**：
  - Rust 5-crate 全量回归测试（`. .\scripts\use-project-cache.ps1; cargo test -p fury-agent -p fury-shared -p fury-platform -p fury-server -p fury-desktop`）：
    - `fury-agent`：`332 passed; 0 failed; 3 ignored`（`29.66s`，含 `system_isolation_status_reports_portable_and_strict_modes` 与 `strict_wfp_mode_refuses_launch_fail_closed_when_unprivileged`）
    - `fury-desktop`：`47 passed; 0 failed`（`47.77s`）
    - `fury-platform`：`19 passed; 0 failed`（`0.28s`，含降权继承 `Carrier` 句柄与便携/严格 WFP 单元测试）
    - `fury-server`：`61 passed; 0 failed`（`1.97s`）
    - `fury-shared`：`132 passed; 0 failed`（`84.30s`）
    - Doc-tests（`fury_platform`、`fury_shared`）：`0 failed`
  - 桌面前端构建检查（`desktop`: `npm run build` / `tsc --noEmit && vite build`）：`119 modules transformed`，`3.06s` 构建通过，退出码 `0`。
  - 隐私扫描（`git grep -n -I -E` 检查 `platform-rs/src`、`agent/src`、`desktop/src`、`desktop/src-tauri/src`、`shared-rs/src`）：退出码 `1`（零命中）。
- **Git Commit**：
  - `checkpoint/29-phase3-windows-wfp-and-deelevate`（本地 `main`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #34 — 2026-11-30 11:26 (+08:00) | 本地 Release 打包（`v0.7.5.2`）与脱敏公开仓库发布（`prism`）

- **操作内容**：
  1. **桌面依赖锁定校验与 Go 网关全量单测**：
     - 运行 `services/net-gateway` 全量 Go 单元测试（`go test ./...`）通过；
     - 在 `desktop/` 执行 `npm ci`，使本地 `@tauri-apps/api` / `@tauri-apps/cli` 严格恢复为 `package-lock.json` 与 `Cargo.lock` 一致的 `2.12.4` / `2.12.5`，消除 Tauri CLI 主次版本不匹配报错。
  2. **构建 Windows `v0.7.5.2` Release 二进制与便携包**：
     - 通过 `scripts/build-portable-release.ps1 -Version "0.7.5.2" -RebuildGateway` 完成全量 Release 编译打包（注入 `PRISM_APP_VERSION=0.7.5.2`）：
       - `target/release/fury-desktop.exe`（`21,926,912` 字节）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（`23,507,968` 字节）
       - `target/release/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（`39,622,656` 字节）
       - `dist-release/prism-browser-pro-0.7.5.2-windows-x64-portable.zip`（`31,961,579` 字节，SHA-256：`15b20dc6115e669e0fc92e65b89fccba31b57bc1f9679cafa9ac6025b08a265e`）与 `dist-release/latest-portable.json`。
  3. **公开仓库脱敏发布（`prism` `main` + 标签 `v0.7.5.2`，当轮未执行推送）**：
     - 原计划随后推送至 `prism`，但该轮在本地提交 `861a9be` 后中断，未实际执行 `prism` 推送与打标；真实对齐推送由 Entry #35 接续完成。
- **验证结果**：
  - `services/net-gateway` Go 测试（`go test ./...`）：`internal/api`（`3.312s`）、`internal/guard`（`1.848s`）、`internal/probe`（`0.996s`）、`internal/router`（`1.386s`）、`internal/subscription`（`0.713s`）全部 `ok`。
  - `scripts/build-portable-release.ps1` 构建退出码 `0`（前端 `vite build` 119 modules `3.42s`，Rust Release 全量编译及打包无错）。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/30-release-v0.7.5.2`（本地 `main`，实际 `prism` 推送已延后并合并入 Entry #35）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #35 — 2026-12-01 15:46 (+08:00) | 整合断流/内置代理加固、修正测试与四段式版本握手，重编发布 `v0.7.5.2`

- **操作内容**：
  1. **合入 Codex 6 项功能/防泄漏修复与协作约束**（`AGENTS.md`、`CONTRIBUTING.md`、`docs/network-egress-architecture.md`、`shared-rs/src/api.rs`、`services/net-gateway/**`、`agent/src/**`、`desktop/**`）：
     - **Chrome 158 完整性状态透传**：在 `Agent` 状态与桌面 `Shell` 增加 `core_integrity_status`（区分 `migration_required` 与 `corrupted`），损坏或缺失清单时引导进入「内核管理」修复而不误提示重复下载。
     - **批量体检分批与动态超时**：`subscriptions.probeNodes` 按每批最多 24 个节点分批并发探测，桌面端 `answer_within` 按批数动态放宽 IPC 超时预算（126 节点 → 390s），消除大订阅体检超时报错。
     - **`fury.invalid` 开始页持久令牌 + 独立 `RuntimeTmpDir`**：为每个环境持久化 `.fury-start-page-token`（只读迁移旧 `History`），探测探针保持每次生成；Chromium/Gecko 每次启动分配独立按启动隔离的 `runtime-tmp`（`RuntimeTmpDir` RAII 清理），避免 BITS 遗留锁文件引发 Windows `os error 32`。
     - **软件专用「内置代理（sing-box）」**：新增 `/v1/client-proxy` 带认证回环入口与桌面端 Fail-Closed 延迟客户端构造（`client_net.rs`、`commands.rs`、`Settings.tsx`、`server.go`），确保软件自身更新、内核下载与订阅同步严格走所选节点。
     - **窗口节点失联断流与 IPv4 优先检测**：窗口网关路由固定 `strict_global`（移除前端绕行/白名单分流选项）、代理窗口禁用 `localhost`/`@local` 导航直连、网关上游强制 SOCKS5 认证校验、商店扩展下载借用临时严格窗口租约、Chromium 追加 `--component-updater=disable-background-downloads` 与非代理 UDP WebRTC 偏好、全局 WFP 强制不可被单环境配置取消；「检测本地网络」优先使用 IPv4 探测并在全失败后回退 IPv6。
  2. **修复回归测试失败与四段式版本握手对齐**：
     - 更新 `agent/src/relay.rs` 中 `a_login_redirect_to_localhost_reaches_the_app_and_a_page_fetch_does_not` 改为显式使用 `Upstream::Direct` 验证直连环境的本机回调放行（代理环境拒绝本机导航已由 `proxy_failure_does_not_open_a_local_navigation_route` 覆盖）。
     - 在 `agent/src/main.rs` 新增 `app_version()` 统一读取 `PRISM_APP_VERSION` 并接入 `ipc.rs`（`status`）、`mcp.rs` 与 CLI 帮助；同步更新 `desktop/src-tauri/src/agent.rs` `retire_other_version()` 使用 `crate::update::current_version()` 比对，彻底消除四段式小版本升级后桌面端自报 `0.7.5` 或无法自动替换后台旧 Agent 的问题。
     - 在 `.gitignore` 补充 `/docs/handoff-*.md`，使本地跨工具交接笔记不进入版本控制与公开仓库。
  3. **重编对齐 Windows `v0.7.5.2` 便携版全套产物并发布 `prism`**：
     - 注入 `PRISM_APP_VERSION=0.7.5.2` 执行 `scripts/build-portable-release.ps1 -Version "0.7.5.2" -RebuildGateway`：
       - `target/release/fury-desktop.exe`（`21,980,672` 字节，SHA-256：`a60321f120c5416950fac14e3da9beb3710edcc091f69c922ea58acb4da3e937`，内置 `0.7.5.2`）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（均 `23,607,808` 字节，SHA-256：`c30c426311c515bb427218c977dfc2d1e13108800a60b25be95a3518a89d77df`，运行时输出 `fury-agent 0.7.5.2`）
       - `target/release/mz-net-gateway.exe`、`desktop/src-tauri/binaries/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（均 `39,627,264` 字节，SHA-256：`7d2d7ea43e032907b4ac453247f419a20a237ed1f0fd5fbe0267db8141e50c1e`）
       - `dist-release/prism-browser-pro-0.7.5.2-windows-x64-portable.zip`（`32,010,953` 字节，SHA-256：`fe564fc1440e3d0310db34099bb964565e17144c4286c85b81e37cf6b7498063`）与 `dist-release/latest-portable.json`（`"version": "0.7.5.2"`）。
     - 基于本地 `main^{tree}` 使用隐私邮箱 `losearchcode@users.noreply.github.com` 生成单次脱敏提交 `prism-publish` 与附注标签 `v0.7.5.2`，推送至远端 `prism` 触发 GitHub Actions 发布流水线。
- **验证结果**：
  - Rust 5-crate 全量回归测试（`cargo test -p fury-agent -p fury-shared -p fury-platform -p fury-server -p fury-desktop`）：
    - `fury-agent`：`338 passed; 0 failed; 3 ignored`（`30.98s`）
    - `fury-desktop`：`48 passed; 0 failed`（`60.56s`）
    - `fury-platform`：`19 passed; 0 failed`（`0.27s`）
    - `fury-server`：`61 passed; 0 failed`（`2.30s`）
    - `fury-shared`：`132 passed; 0 failed`（`88.26s`）
    - Doc-tests（`fury_platform`、`fury_shared`）：`0 failed`
  - `services/net-gateway` Go 测试（`go test ./...`）5 个包全部 `ok`；桌面 `npx tsc --noEmit` 与 Release `vite build`（119 modules，`4.90s`）通过。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/31-codex-hardening-version-sync-v0.7.5.2`（本地 `main`）
  - 公开仓库发布 Tag：`v0.7.5.2`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #36 — 2026-12-01 16:48 (+08:00) | 直连浮窗原位检测、直连开启二次确认、代理池排版重构与 `v0.7.5.3` 发布

- **操作内容**：
  1. **直连环境检测改为悬浮窗原位展示**（`desktop/src/{proxyAction.ts, App.tsx, components/ProfileTable.tsx, components/NetworkChip.tsx}`）：
     - 将行级直连本地网络探测状态收归 `directProbeActions`，点击「检测本地网络」后通过 `keepOpen()` 保持阶段悬浮窗开启，并原位渲染出口 IP、国家/城市、延迟与错误详情，不再跳转到顶部全局通知栏。
  2. **无代理直连默认关闭与防 IP 泄露二次确认**（`desktop/src/{components/ProfileDialog.tsx, i18nPro.ts, styles.css}`）：
     - 「允许无代理直连启动」在新建与切入「不使用代理（本地直连）」分页时均保持默认关闭，保存时不再隐式打开 `allow_no_proxy`；主动拨动开启时先弹出显眼黄色风险确认框提示实体机公网 IP 外泄风险，用户显式确认后才启用。
  3. **代理池视图排版对齐、折叠记忆与多维筛选**（`desktop/src/components/SubscriptionsView.tsx`、`i18nPro.ts`、`styles.css`）：
     - 统一双列添加/导入卡片底部的「保存并同步」与「导入节点」按键基线水平对齐；
     - 为收起/展开「添加导入」与「订阅列表」增加 `localStorage` 记忆（`prism.subs.showSetup` / `prism.subs.showSubs`）；
     - 订阅源下拉框（取消 100% 宽度拉伸）与「仅孤立节点」开关同行排布，「批量真连接体检 (N)」移至该行右侧并按当前筛选结果实时显示探测数量；
     - 搜索框下移至第二行，同行追加「地区」、「状态」、「协议」三个筛选下拉框及「重置筛选」按钮。
  4. **构建并发布 `v0.7.5.3` Windows 便携版**（`scripts/build-portable-release.ps1`、`prism` `main` + `v0.7.5.3`）：
     - 通过 `scripts/build-portable-release.ps1 -Version "0.7.5.3" -RebuildGateway` 统一重编：
       - `target/release/fury-desktop.exe`（`21,984,768` 字节，SHA-256：`c13ae331a8b3c77879f7d38b21545e75027c78f4b083a3aaa9863b1f5cb60314`，内置 `0.7.5.3`）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（均 `23,607,808` 字节，SHA-256：`eedaec8a598d2222bc9a20bdec77f53dc64cb88c8719ce151a1f301ea092bd50`，运行时输出 `fury-agent 0.7.5.3`）
       - `target/release/mz-net-gateway.exe`、`desktop/src-tauri/binaries/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（均 `39,627,264` 字节，SHA-256：`5a7c92b9ba2d6b1741209a82275c1cc194b63b1cecb6ea062ac380b6f68715c4`）
       - `dist-release/prism-browser-pro-0.7.5.3-windows-x64-portable.zip`（`32,013,227` 字节，SHA-256：`6bc56fa24d8a15303161867dba6d9e34584860fb8143b337e1765344e8c8b8e6`）与 `dist-release/latest-portable.json`（`"version": "0.7.5.3"`）。
     - 生成单次脱敏提交 `prism-publish` 与附注标签 `v0.7.5.3` 并推送至 `prism`。
- **验证结果**：
  - `cargo test -p fury-desktop`：`48 passed; 0 failed`（`53.15s`）。
  - Release 前端构建（`tsc --noEmit && vite build`）：`119 modules transformed`（`2.98s`）及 `fury-desktop.exe` 全量优化编译通过，退出码 `0`。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/32-direct-popover-safety-and-subs-toolbar`（`abde7e9`）→ `checkpoint/33-release-v0.7.5.3`（本地 `main`）
  - 公开仓库发布 Tag：`v0.7.5.3`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #37 — 2026-12-01 17:43 (+08:00) | 直连图标状态点、批量体检状态解耦、可用节点置顶排序与 `v0.7.5.4` 发布

- **操作内容**：
  1. **直连图标右上角补全状态圆点**（`desktop/src/components/NetworkChip.tsx`）：
     - 移除 `kind !== "direct"` 渲染限制，使本地直连图标在右上角正常显示 `.netDot`（正常绿点、检测中琥珀色脉冲、异常红点）。
  2. **代理池加载状态解耦与可用节点优先置顶排序**（`desktop/src/components/SubscriptionsView.tsx`）：
     - 将原全局共用 `busy` 拆分为 `gwBusy`、`syncingSub`、`importingUris`、`probingBatch`、`refreshing` 五个互不干扰的独立加载状态，使批量真连接体检不再引起「保存并同步」/「导入节点」误进入加载中；
     - 在 `filteredNodes` 增加排序逻辑，将正常可用节点按 `latency_ms` 升序置于最上方，其次为未体检节点与不可达节点。
  3. **构建并发布 `v0.7.5.4` Windows 便携版**（`scripts/build-portable-release.ps1`、`prism` `main` + `v0.7.5.4`）：
     - 通过 `scripts/build-portable-release.ps1 -Version "0.7.5.4" -RebuildGateway` 重编：
       - `target/release/fury-desktop.exe`（`21,984,768` 字节，SHA-256：`9072906e59e9f8dedf51eb71b70a921f197730520502d97322f3ea1ee07595e3`，内置 `0.7.5.4`）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（均 `23,607,808` 字节，SHA-256：`1d7fd2932c3c1a0d7362a03116750db06872eb2cd5a30fc9bfacf5860851becf`，运行时输出 `fury-agent 0.7.5.4`）
       - `target/release/mz-net-gateway.exe`、`desktop/src-tauri/binaries/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（均 `39,627,264` 字节，SHA-256：`4bbd89894c4e39388a7a418475e3cb3768a884b6764518c68fda5c3a57748370`）
       - `dist-release/prism-browser-pro-0.7.5.4-windows-x64-portable.zip`（`32,014,238` 字节，SHA-256：`98a7be74d172880321e5c45075eda034feb1f46881d200971b6ff50dea5e7127`）与 `dist-release/latest-portable.json`（`"version": "0.7.5.4"`）。
     - 基于本地 `main^{tree}` 生成脱敏提交 `prism-publish` 与附注标签 `v0.7.5.4` 推送至 `prism`。
- **验证结果**：
  - Release 前端构建（`tsc --noEmit && vite build`）：`119 modules transformed`（`2.68s`）及 `fury-desktop.exe` 优化编译通过，退出码 `0`。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/34-direct-dot-isolated-probe-busy-and-healthy-first`（`0f63851`）→ `checkpoint/35-release-v0.7.5.4`（本地 `main`）
  - 公开仓库发布 Tag：`v0.7.5.4`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #38 — 2026-12-01 19:49 (+08:00) | 内核校验指纹缓存、前端 SWR 预热、Windows Camoufox 启动/关闭树修复与 `v0.7.5.5` 发布

- **操作内容**：
  1. **内核校验状态指纹缓存与首次并发扫描**（`agent/src/kernels.rs`、`agent/src/ipc.rs`）：
     - 引入基于可执行文件路径、文件大小、`mtime` 纳秒、清单版本号及期望 SHA-256 的进程内缓存 `VERIFICATION_CACHE`，将全量 SHA-256 计算缓存复用；
     - `list_with_status` 使用 `std::thread::scope` 对多内核执行并发检查，下载完成或删除后调用 `invalidate_verification_cache` 失效对应条目；
     - `status` 探测走 `verify_kernel_cached`，而 `resolve_for_launch` 与显式 `verify_kernel` 仍执行非缓存全量 SHA-256 校验，确保启动安全性不降级。
  2. **前端内核列表 SWR 内存缓存与后台预热**（`desktop/src/api.ts`、`desktop/src/App.tsx`、`desktop/src/components/KernelsView.tsx`、`desktop/src/components/ProfileDialog.tsx`）：
     - 新增模块级 `cachedKernelsList` 与 `api.cachedKernels()`，在 `App.tsx` 挂载阶段后台预热内核列表，并在 `KernelsView` 与 `ProfileDialog` 初始化时优先使用缓存立即渲染。
  3. **Windows Camoufox 启动参数与进程子树关闭修复**（`agent/src/gecko_launcher.rs`、`platform-rs/Cargo.toml`、`platform-rs/src/process.rs`）：
     - `gecko_launcher.rs` 抽取 `build_gecko_args`，补充 `-allow-downgrade` 与 `MOZ_ALLOW_DOWNGRADE=1`、Windows 下的 `-wait-for-browser`、清理 `MOZ_LAUNCHER_PROCESS`、移除起始 URL 前多余的 `--` 分隔符并将 `create_no_window` 设为 `false`；
     - `platform-rs` 引入 `Win32_System_Diagnostics_ToolHelp` 特性，在 `win::post_close` 中通过 `collect_process_subtree` 遍历并投递 `WM_CLOSE` 至整个进程子树，解决 Windows 下 Camoufox 多进程无法完整退出问题。
  4. **构建并发布 `v0.7.5.5` Windows 便携版**（`scripts/build-portable-release.ps1`、`prism` `main` + `v0.7.5.5`）：
     - 通过 `scripts/build-portable-release.ps1 -Version "0.7.5.5" -RebuildGateway` 重编：
       - `target/release/fury-desktop.exe`（`21,983,232` 字节，SHA-256：`e2807fc4262c1f6a6f7128ba2532e50aa284972cdbe162dfcd19651ff94f1b42`，内置 `0.7.5.5`）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（均 `23,680,512` 字节，SHA-256：`5c210406e505a8f3f344e12e6c79a4ebb3c6d91020792f2d1cfbe30ce57d0f42`，运行时输出 `fury-agent 0.7.5.5`）
       - `target/release/mz-net-gateway.exe`、`desktop/src-tauri/binaries/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（均 `39,627,264` 字节，SHA-256：`e2acf04c23cab0d040da441e1d7c4595d3bd60646e2b690caa8e0593a6c5a5d4`）
       - `dist-release/prism-browser-pro-0.7.5.5-windows-x64-portable.zip`（`32,038,344` 字节，SHA-256：`4bc7af48cd9a997c52a37b142ea131556e3ad1bcf0b2c000af97d8d42481621d`）与 `dist-release/latest-portable.json`（`"version": "0.7.5.5"`）。
     - 基于本地 `main^{tree}` 生成脱敏提交 `prism-publish` 与附注标签 `v0.7.5.5` 推送至 `prism`。
- **验证结果**：
  - 核心与桌面测试（`a18f1e5`）：`fury-agent` `339 passed; 0 failed; 3 ignored`、`fury-desktop` `48 passed; 0 failed`、`fury-platform` `19 passed; 0 failed`；前端构建 `119 modules transformed`（Release `2.65s`），`fury-desktop.exe` 优化编译通过，退出码 `0`。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/36-kernel-cache-perf-and-camoufox-win-launch`（`a18f1e5`）→ `checkpoint/37-release-v0.7.5.5`（本地 `main`）
  - 公开仓库发布 Tag：`v0.7.5.5`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```

---

## Entry #39 — 2026-12-02 11:14 (+08:00) | 「不使用代理」窗口跟随软件自身网络环境改造与 `v0.7.5.6` 发布

- **操作内容**：
  1. **客户端内置网关绑定复用与软件网络解析**（`agent/src/net_gateway.rs`、`agent/src/client_net.rs`）：
     - 为 `NetGatewayManager` 新增 `client_proxy_binding` 缓存与返回 `GatewayBindResponse`，供无独立代理窗口复用共享客户端内置代理；
     - 在 `client_net.rs` 新增 `ClientWindowUpstream`、`parse_client_proxy_url`、`resolve_window_upstream_with` 与 `resolve_window_upstream`，使未配独立代理且启用 `allow_no_proxy` 的窗口按「设置 → 网络设置」联网（`direct` → 直连；`system` → 已启用系统代理或直连；`custom` → 按协议与账密构建上游，未配主机/端口 Fail-Closed；`builtin` → 绑定 `mz-net-gateway` 内置节点，节点缺失/失效 Fail-Closed）。
  2. **浏览器启动与扩展安装接线**（`agent/src/ipc.rs`）：
     - 在 `Agent::launch` 与 `ext_install` 中当无独立代理/网关且 `allow_no_proxy == true` 时接入 `resolve_window_upstream`；软件网络为代理模式时将 `has_effective_proxy` 置为 `true` 以统一驱动出口 IP/时区/语言探测与 `protect_proxy_route`，同时保持关闭窗口不解绑客户端共享节点与原有 Fail-Closed 护栏。
  3. **前端文案、出口探测与状态卡片联动**（`desktop/src/api.ts`、`desktop/src/App.tsx`、`desktop/src/components/ProfileDialog.tsx`、`desktop/src/components/ProfileTable.tsx`、`desktop/src/components/NetworkChip.tsx`、`desktop/src/i18nPro.ts`、`desktop/src/i18n.ts`）：
     - 在 `api.ts` 抽取共享探测函数 `probeEffectiveClientNetwork`，使列表与编辑弹窗的「检测软件网络出口」逻辑与后端一致；
     - 将无代理模式与风险确认弹窗、Badge 与悬浮窗文案更新为「不使用代理（软件网络） / 跟随软件网络」，补充软件网络模式标签并联动展示软件出口状态。
  4. **构建并发布 `v0.7.5.6` Windows 便携版**（`scripts/build-portable-release.ps1`、`prism` `main` + `v0.7.5.6`）：
     - 通过 `scripts/build-portable-release.ps1 -Version "0.7.5.6" -RebuildGateway` 重编：
       - `target/release/fury-desktop.exe`（`21,983,232` 字节，SHA-256：`f680fa10e04396c41939a0cd3a27a921aeee7d26caa51cee1bc7de2e5661d101`，内置 `0.7.5.6`）
       - `target/release/fury-agent.exe` 与 `desktop/src-tauri/binaries/fury-agent-x86_64-pc-windows-msvc.exe`（均 `23,705,600` 字节，SHA-256：`ace03275cd2afce97ee13b5af850dc3532bcdbe076e1fe776caf51f311844ec7`，运行时输出 `fury-agent 0.7.5.6`）
       - `target/release/mz-net-gateway.exe`、`desktop/src-tauri/binaries/mz-net-gateway.exe` 与 `services/net-gateway/bin/mz-net-gateway.exe`（均 `39,627,264` 字节，SHA-256：`b6d4b5ab24357c37f19653216038a80e143edb6d00126ab577a2da8307a716fc`）
       - `dist-release/prism-browser-pro-0.7.5.6-windows-x64-portable.zip`（`32,048,645` 字节，SHA-256：`d694a4ac93988f25fd7664e83319535da41b4b56c921e27c6f099adaa46f2119`）与 `dist-release/latest-portable.json`（`"version": "0.7.5.6"`）。
     - 基于本地 `main^{tree}` 生成脱敏提交 `prism-publish` 与附注标签 `v0.7.5.6` 推送至 `prism`。
- **验证结果**：
  - 隔离单元测试：`fury-agent` `client_net`（`8 passed; 0 failed`）与 `ipc`（`21 passed; 0 failed`）全部通过，`fury-desktop` `48 passed; 0 failed`；前端构建 `119 modules transformed`（Release `4.24s`），`fury-desktop.exe` 优化编译通过，退出码 `0`。
  - 全仓库隐私扫描（本机用户路径、盘符路径、个人邮箱及测试订阅关键字）：零命中。
- **Git Commit / Tag**：
  - 本地提交：`checkpoint/38-allow-no-proxy-follows-client-network`（`460ee59`）→ `checkpoint/39-release-v0.7.5.6`（本地 `main`）
  - 公开仓库发布 Tag：`v0.7.5.6`（remote `prism`）
- **回退命令**：
  ```powershell
  git reset --hard HEAD~1
  ```
