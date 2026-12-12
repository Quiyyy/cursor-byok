# 维护与开发

本项目由 [Quiyyy/cursor-byok](https://github.com/Quiyyy/cursor-byok) 的维护团队持续开发。`origin`、问题反馈、文档和发布资产均以本仓库为准，日常开发从 `main` 创建 `codex/` 分支。

先阅读 [AGENTS.md](./AGENTS.md)。产品使用见[使用指南](./docs/GETTING_STARTED.md)，模块职责见[架构说明](./docs/ARCHITECTURE.md)，修复范围见[维护状态](./docs/MAINTENANCE_STATUS.md)。

## Agent 维护规范

`AGENTS.md` 只声明核心设计、维护约束与规范路由；实现现状和操作步骤分别见架构说明与本文。每次提交前，按顶层规范完成实现与规范的一致性自检，并确认规范之间没有矛盾。

## 环境与启动

- Rust stable、Cargo、rustfmt 和 Clippy。
- Node.js 22 或更新的兼容版本，以及 npm。
- 运行 BYOK Agent 需要本机 Cursor 安装。Windows 启动时自动从卸载注册表查找安装位置，也可通过 `CURSOR_APP_DIR` 指定要使用的 `resources/app` 目录。安装位置选择、原生入口恢复与本机验证见[维护说明](./server/native-agent/README.md)。
- Tauri 2 对应平台的构建依赖；Windows 使用 MSVC 工具链，Linux 依赖可参照 [CI](./.github/workflows/ci.yml) 的安装步骤。
- Deno 2.9.6 用于插件开发和测试。普通用户可通过应用准备插件运行组件。

开发前可按下方隔离调试说明设置独立数据目录，避免读取日常使用的账号与数据库。

```sh
npm --prefix apps/desktop ci
npm --prefix apps/desktop run dev:web
```

`dev:web` 同时启动 Rust 服务与 Vite。浏览器应访问 Rust 管理服务的 `/__byok-api__/`，开发脚本使用 `http://127.0.0.1:3000/__byok-api__/`；不要把独立 Vite 地址当作管理 API 的来源。

桌面开发：

```sh
npm --prefix apps/desktop run tauri:dev
```

`make dev-web`、`make dev-desktop` 是对应快捷入口。独立服务入口为 `server/src/bin/cursor-server.rs`，前端构建后可用 `make dev-server` 启动。

## 检查

```sh
npm --prefix apps/desktop run check
npm --prefix apps/desktop run test:state
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
node server/native-agent/build.mjs --check
node --test server/native-agent/*.test.mjs server/cursor-service/*.test.mjs server/cursor-service/examples/mcp/*.test.mjs
deno test --config server/plugins/build-in/grok-auth/deno.json server/plugins/build-in/grok-auth/
deno test --config server/plugins/build-in/codex-auth/deno.json server/plugins/build-in/codex-auth/
deno test --config server/plugins/build-in/chatgpt-auth/deno.json server/plugins/build-in/chatgpt-auth/
deno test --config server/plugins/build-in/antigravity-auth/deno.json server/plugins/build-in/antigravity-auth/
deno test --import-map server/src/plugin/sdk/import-map.json server/src/plugin/sdk/oauth_test.ts
```

宿主凭据测试需将 `DENO_TEST_EXECUTABLE` 设置为 Deno 可执行文件路径，再运行：

```sh
cargo test --package cursor-server --lib plugin:: -- --include-ignored
```

集成测试使用临时目录中的 `PluginRuntime::in_directory` 与 `PluginRegistry::in_directory`；不要调用会读取正式账号目录的 `managed()`。基准测试有独立的[运行说明](./support/benchmarks/semble/README.md)。

CI 包含前端类型与生产构建检查、Linux Rust 检查和测试、Windows/macOS 桌面 Rust 检查，以及插件凭据生命周期测试。原生网关、取消、重试及管理页面的自动化覆盖与运行方式见[自动化验收](./docs/testing.md)。

## 检查 Cursor 更新兼容性

### 本地适配与项目默认源码

用户从 **适配 → 复制 Agent 指令** 交接给编程助手，也可以选择 **打开服务源码** 手动维护。工作副本只附一份 [AGENTS.md](server/cursor-service/AGENTS.md)。先审阅改动，验证和应用都会以当前用户权限运行本地驱动。项目验收使用隔离安装和数据目录。[使用指南](./docs/GETTING_STARTED.md#适配)

在工作副本运行 `node byok.cjs activate`，宿主预检并在请求结束后切换。命令等待本次 `activation.id` 对应的结果。接管关闭时只保存，命令返回 `saved`，请勿在 Agent 的调用链中自行关闭再开启接管。用 `node byok.cjs status` 核对结果。用 `node byok.cjs reference driver/patch.mjs` 获取单个默认文件，用 `node byok.cjs guide` 查询接口。底层接口说明也可读取 `GET /__byok-api__/api/harness/cursor/adapter/reference` 的 `guide`。

管理端点为 `/__byok-api__/api/harness/cursor/service`。GET 查询状态，POST 接收 JSON 字符串。`"activate"` 对应上述应用流程，`"check"` 只预检，`"apply"` 仅预检和保存。`"sync"` 将默认更新合入草稿并返回 `updated` 与 `conflicts`，`"builtin"` 选用默认适配并保留工作副本。

| 变动 | 工作副本 | 项目默认源码 |
| --- | --- | --- |
| 客户端识别、资源声明、协议协商与模型绑定 | `byok-package.json`、`service.mjs` | [接管服务](server/cursor-service/service.mjs)、[服务协议](server/native-agent/adapter/AGENTS.md#服务协议) |
| 模型菜单、模型 RPC、更新请求与响应、结构识别 | `cursor-adapter.mjs`、`model-picker.mjs`、`structure.mjs` | [适配接口](server/native-agent/adapter/AGENTS.md) |
| 安装清单、原生入口、控制、搜索、路由和还原 | `driver/` 中的清单及 JS 模块 | [原生驱动](server/native-agent/README.md) |

维护项目随附版本时，`server/native-agent/driver.json` 描述驱动和安装文件范围。修改默认适配、运行器或依赖后执行 `node server/native-agent/build.mjs`，再运行上面的检查。生成的 `vendor.bundle.mjs` 包含依赖和内置适配，`runtime.bundle.mjs` 是独立服务运行器。驱动模块随二进制文件以源码提供。依赖许可见[第三方说明](./docs/THIRD_PARTY.md#cursor-原生运行时与入口安装器)。

### Agent 自动应用回归

在仓库根目录运行 `cargo build --locked -p cursor-server --bin cursor-server`，将 `CURSOR_BYOK_TEST_SERVER` 设为产出的服务端可执行文件路径，再运行 `node --test server/cursor-service/acceptance/activate.mjs`。测试使用隔离模型网关，覆盖关闭时仅保存、等待流式响应结束、切换成功和失败回滚。无需安装 Cursor。

### 原生接管服务盲测

冻结桌面和服务端的原生对话验收需要 Windows、Cursor 3.30.8 原始构建和桌面依赖。从仓库根目录运行以下命令。把示例路径换成原始安装副本的 `resources/app`，示例使用默认 Cargo 输出目录。

```powershell
$env:CURSOR_3308_APP = 'D:/fixtures/Cursor-3.30.8/resources/app'
cargo build -p cursor-server --bin cursor-server --locked
$hostTest = cargo test -p cursor-server --lib --no-run --locked --message-format=json |
  ForEach-Object { $_ | ConvertFrom-Json } | Where-Object { $_.profile.test -and $_.executable } |
  Select-Object -Last 1 -ExpandProperty executable
npm --prefix apps/desktop run tauri:build -- --debug --no-bundle --config "$(Resolve-Path server/cursor-service/acceptance/tauri.json)"
$kit = Join-Path $env:TEMP ("byok-native-accept-" + [guid]::NewGuid())
node server/cursor-service/acceptance/desktop.mjs prepare $kit ./target/debug/cursor-byok-desktop.exe ./target/debug/cursor-server.exe $hostTest $env:CURSOR_3308_APP
```

`prepare` 验证原构建可以选模和对话，再同时改变测试副本的目录工厂和模型发现响应格式，要求旧工作副本失效。交给独立 Agent 的材料在 `$kit/exercise`。从这个目录执行 `probe.ps1 check`、`trial` 和 `old`，分别验证预检、新构建和旧构建。两轮回复来自回环 SSE 提供商，经 Cursor 原生 Runtime 输出。维护者可执行 `node server/cursor-service/acceptance/desktop.mjs recover $kit`，在对话后中断测试宿主，由冻结桌面端的管理接口停用，再逐文件比对。结果见 `events.jsonl` 和 `frozen.json`。

模拟客户端还会更改发现函数的导出名、两种目录 RPC 的消息外层，并按请求中嵌套的版本号读取默认模型。验收会交替发送两个版本的请求，以检查响应缓存。执行 `node server/cursor-service/acceptance/desktop.mjs controls $kit` 可分别撤回模型菜单工厂名、发现函数名和发现响应的修复，核对预检报错。修复通过后，`node server/cursor-service/acceptance/desktop.mjs workflow $kit` 会在冻结的桌面页面点击「恢复默认」和「应用修改」，核对生效状态及工作副本内容。

要验证以前交付的源码，将 `BYOK_TEST_ADAPTER_WORKSPACE` 指向旧工作目录，再运行 `node server/cursor-service/acceptance/desktop.mjs old $kit`。该次会使用原始 Cursor 构建和旧源码，并以 `legacy` 记录结果。测试只读取指定目录；下一次 `trial` 会重新应用本轮 Agent 的草稿。

`$kit/exercise` 下的 `probe.ps1 sample` 可查看嵌套菜单版本请求的诊断样例。维护者在修复通过后可执行 `node server/cursor-service/acceptance/desktop.mjs compat $kit`，从旧适配 API 应用、从服务 API 恢复，再交换入口，核对两者指向同一个工作目录和生效快照。

### 独立更新本地驱动

复用上一节的 Windows 隔离构建和 `$hostTest`，新建另一套验收目录。脚本在模拟更新后修改工作副本中的 `driver/route.cjs`，验证驱动修改、原生对话与安装还原。两步之间保持桌面、服务端和测试宿主不变。

```powershell
$kit = Join-Path $env:TEMP ("byok-native-accept-driver-" + [guid]::NewGuid())
node server/cursor-service/acceptance/desktop.mjs driver-prepare $kit ./target/debug/cursor-byok-desktop.exe ./target/debug/cursor-server.exe $hostTest $env:CURSOR_3308_APP
node server/cursor-service/acceptance/desktop.mjs driver-update $kit
```

### 接管包独立协议回归

使用同一个隔离 Tauri 构建及 `cursor-server.exe`，从 Cursor 3.30.8 的原始资源创建独立目录。此场景通过完整桌面启停，省去 Rust 测试宿主。

```powershell
$kit = Join-Path $env:TEMP ("byok-native-accept-flow-" + [guid]::NewGuid())
node server/cursor-service/acceptance/desktop.mjs flow-prepare $kit ./target/debug/cursor-byok-desktop.exe ./target/debug/cursor-server.exe $env:CURSOR_3308_APP
```

将 `$kit/exercise` 交给独立 Agent。它只编辑服务工作副本，根据公开安装贡献点和 `observations.json` 实现客户端的多步握手。黑盒 `probe.ps1 inspect`、`check`、`trial` 分别读取安装清单、预检和执行全流程。夹具没有旧 Host 或 Workbench；选单协议是模拟的，模型消息通过未修改的 Cursor Runtime 和回环提供商实际传输。测试核对宿主重启、停用、授权失效，以及编辑器文件和用户设置的一致性。

### 历史安装布局回归

独立 Agent 的结构识别回归使用 Windows Cursor 3.28.7 和 3.30.8 的原始安装目录。指定两个 `resources/app` 目录后运行以下命令。测试核对版本和 commit，在临时副本执行旧规则失败、新规则通过、安装、目录生成和还原。验证自己的修复时设置 `BYOK_TEST_ADAPTER_WORKSPACE` 指向已编辑的工作副本；省略时使用仓库内置源码。

```powershell
$env:CURSOR_3287_APP = 'D:/fixtures/Cursor-3.28.7/resources/app'
$env:CURSOR_3308_APP = 'D:/fixtures/Cursor-3.30.8/resources/app'
node --test server/native-agent/acceptance/historical-layouts.mjs
```

### 联合改名盲测

从仓库根目录构建 `cursor-server` 后，给验收脚本提供 3.30.8 原始安装目录和本次构建的服务端。脚本在新目录保存固定的可执行文件，复制测试所需的 Cursor 文件，并给 Host 控制字段、Workbench 的拓扑属性和查询方法、模拟客户端的模型 RPC 改名。改名前要求原工作副本通过；改名后要求旧预检失败并且新路径取不到配置的默认模型。

```powershell
$kit = Join-Path $env:TEMP ("byok-joint-" + [guid]::NewGuid())
cargo build -p cursor-server --bin cursor-server --locked
node server/native-agent/acceptance/joint-rename.mjs prepare $kit $env:CURSOR_3308_APP ./target/debug/cursor-server.exe
```

将 `$kit/exercise` 交给独立测试者，只提供工作副本、客户端观测和黑盒 `probe.ps1`。依次用 `check`、`rpc` 确认原始失败，使用 `inspect` 查看草稿匹配计数。修改工作副本后，重跑 `check`，执行 `apply`，再用 `rpc` 验证新服务进程返回的默认模型 ID。执行期间不要重编 BYOK。完成后由维护者核对安装、原生模型目录和还原：

```powershell
node server/native-agent/acceptance/joint-rename.mjs verify $kit
```

### Windows 版本管理

Windows 更新管理使用已保存、下次启用的适配快照查询候选版本，运行中的进程保持原版本。由 `cursor-adapter.mjs` 中的 `updateRequest` 构造官方查询、`readUpdate` 解析响应。宿主验证更新来源、安装包签名和产品信息，在解包副本上检查接管包的计划、兼容性、选模与原生驱动。候选状态绑定实际检查的安装包、构建和适配版本。官方更新接口的安装包标识可能不同于 `product.json` 的 commit，产品构建取自解包文件。

需要判断模型、原生工具、Stop 或 Steer 的实际行为时，使用隔离安装和用户目录运行对应场景，并在[维护状态](./docs/MAINTENANCE_STATUS.md)中记录编辑器构建、实际 Harness 和验收范围。

更新管理回归：

```sh
cargo test --package cursor-server --lib local_app::update
npm --prefix apps/desktop run test:ui -- cursor-updates.spec.mjs
```

Windows 进程测试编译并启动临时目录内的隐藏窗口夹具，验证正常关闭、参数保留和用户拒绝退出；不会操作日常 Cursor。签名安装包只读测试默认忽略，设置 `CURSOR_UPDATE_TEST_INSTALLER` 后显式运行 `real_installer_read_only_extraction -- --ignored`，验证签名、解包与预检，不执行安装。真实升级验收仍须使用隔离的 Windows 用户环境，避免官方安装器修改日常安装登记。

## 本地打包与 UI 调试

只编译桌面程序：

```sh
npm --prefix apps/desktop run tauri:build -- --debug --no-bundle
```

完整本地安装包可使用 `make build-desktop`。该命令生成独立本地签名密钥；它不代表正式发布签名。

`CURSOR_BYOK_DATA_DIR` 可指定绝对路径，将数据库、插件、日志和缓存放入独立目录。未设置时使用用户目录下的 `.cursor-byok-v3`。调试使用新建目录与示例数据，不复制正式账号凭据。

Windows 上与安装版同时运行时，创建临时配置，例如：

```json
{
  "identifier": "dev.cursorbyok.desktop.ui-debug",
  "bundle": { "createUpdaterArtifacts": false }
}
```

```sh
npm --prefix apps/desktop run tauri:build -- --debug --bundles nsis --config <临时配置的绝对路径>
```

启动调试程序时，仅在子进程环境中设置 `CURSOR_BYOK_DATA_DIR`，同时将 `APPDATA` 指向独立临时目录，隔离 Cursor 设置。UI 回归使用模拟接管接口，不自动开启真实接管、安装证书或导入正式凭据。

临时标识、签名覆盖、数据库和安装包不提交到仓库。正式 `tauri.conf.json` 保持实际应用标识与更新配置。

### HTTPS 透传诊断

`local_app::proxy` 的接收日志与 `api::cursor::proxy` 的转发日志通过 `request_id` 关联。阶段包含路由选择、等待上游响应头、收到响应头以及响应体完成；结束结果区分 `completed`、`cancelled`、`timeout`、`upstream_error` 和 `body_error`，并记录耗时与响应字节数。诊断标识不作为会话身份，也不会发送给上游；新增日志不记录查询参数、鉴权头或正文。

看到模型请求已完成、Cursor 工具仍等待时，应检查对应官方 RPC 的 HTTPS 透传阶段。只测试本地 HTTP 服务不能覆盖 CONNECT/TLS 入口。隔离回归使用临时 CA、数据库和本地上游代理，不安装证书或读取正式账号：

```sh
cargo test -p cursor-server --lib local_app::proxy::transport_tests
```

截图采用纯前端演示模式，生成步骤见[资产说明](./docs/ASSETS.md)；不需要启动真实账号或模型服务。

## 提交与发布

1. 从当前 `main` 创建分支，保持一个 PR 的变更范围明确。
2. 更新相关文档与本地化，运行对应检查后提交 PR。
3. 等待 CI 通过后合入 `main`。
4. **只有维护者明确要求发布时**，才更新版本、准备发布提交并推送匹配标签。普通合入不触发 Release。

发布入口为 [.github/workflows/release.yml](./.github/workflows/release.yml)，操作规范见 [release 技能](./.agents/skills/release/SKILL.md)。

- 应用版本在 `apps/desktop/package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 和根目录 `Cargo.lock` 中保持一致。
- 发布标签采用 `v<version>`，必须指向已包含在 `origin/main` 中的提交。
- 工作流只响应版本标签，并检查发起账号与当前仓库所有者一致。
- Tauri 更新使用 `latest.json`；Windows 便携更新使用 `portable-latest.json`。当前工作流还生成 `update.json` 供既有客户端使用，移除它应作为单独的更新策略变更。
- 更新签名私钥通过 GitHub Actions secrets 提供，不能提交或打印；资产来源和打包格式见[资产说明](./docs/ASSETS.md)。

## 文档维护

- README 介绍产品、下载和当前使用路径，不记录个人宣传或临时开发过程。
- 使用指南与 UI 标签保持一致；源码截图明确标注演示数据，不承诺尚未发布的版本行为。
- 架构说明只写当前存在的目录；Commit 提示文件 `server/prompt/cursor/commit/` 属于程序资源，不作为普通说明文档批量修改。
- 修复结论关联可验证代码、测试或本仓库 PR；未验证的行为保留为待验收项。
- 图标、字体和第三方代码遵循各自许可，保留 [LICENSE](./LICENSE) 和必要来源记录。
