# 当前架构

Cursor BYOK 是模型网关与桌面管理器。当前源码在 Cursor 已初始化的 Agent Host 中选择完整的原生 `LocalAgentClient`，提示词、工具、执行循环和会话状态均由安装在本机的 Cursor 实现。

## 可编辑的原生接管服务

```text
BYOK 宿主
├── 适配工作副本、已应用快照、服务进程、网关与安装恢复
├── 模型配置、凭据、协议转换、传输与调用记录
└── 可编辑的 Cursor 接管包
    ├── service.mjs + byok-package.json   识别客户端、声明资源、协商选模
    ├── cursor-adapter.mjs 及其模块        模型 RPC、目录、结构识别、更新请求与响应
    └── driver/                           受管理安装、原生入口、运行与搜索桥接
Cursor
└── Agent 执行、工具权限、会话历史、交互与检查点
```

默认适配随桌面发布。用户和编程助手编辑同一份工作副本。Agent 通过 `byok.cjs` 请求应用，桌面和命令行共用宿主的管理接口。接管关闭时只保存。运行中由宿主等待原生网关和模型查询的在途响应结束，再启动候选服务。候选通过校验后才保存和切换。切换期间新的相关请求排队，管理接口仍可查询进度。若启动或校验失败，宿主尝试恢复上一版并报告结果。已加载的原生入口可能需要重启 Cursor 才能刷新。

升级保留自定义快照。「同步默认更新」只合并工作副本中未被用户改动的文件。「恢复默认」选用随附适配并保留草稿。

服务进程在 QuickJS 中向接管包提供 JSON 事件。包读取公开安装清单，声明所需资源，并处理模型协商。模型网关校验授权和选择的模型身份。能直接连接回环模型接口的客户端可通过包定义的协议完成选模，无需安装驱动、证书或代理。

默认包为 Cursor 3.x 请求 `managedInstallation`。工作副本的 `driver/` 包含驱动清单、安装器、结构定位和原生桥接模块。驱动可独立修改，无需项目签发或重建桌面。驱动在本机 Node 环境或 Cursor 进程中执行，权限与当前用户相同。「仅验证」和「应用修改」都会运行候选驱动，请先审查源码。宿主为自定义驱动保存源码和依赖快照，记录实际安装的驱动身份，恢复时优先使用该版本读取备份。驱动 ABI 约定安装清单和备份格式。

Agent 的默认操作见[工作副本指南](../server/cursor-service/AGENTS.md)，服务事件与模型接口见[适配接口参考](../server/native-agent/adapter/AGENTS.md)。MCP 模型目录仅作为[独立示例](../server/cursor-service/examples/mcp/README.md)维护。

## 目录职责

```text
apps/desktop/
├── src/                         # 模型、账号、调用记录、设置与接管开关
└── src-tauri/                   # 桌面生命周期、托盘、更新与资源服务
server/
├── cursor-service/
│   ├── byok.cjs                 # 供工作副本调用管理 API 的本地命令
│   ├── byok-package.json        # 包声明与宿主资源
│   ├── service.mjs              # 默认服务事件与选模协商
│   └── runtime.bundle.mjs       # 随附服务运行器
├── native-agent/
│   ├── adapter/                 # 模型菜单与 RPC、结构识别和更新元数据
│   ├── driver.json              # 原生驱动版本和安装文件清单
│   ├── patch.mjs                # 定位原生入口，注入模型路由与工厂导出
│   ├── route.cjs                # 在原 Agent Host 内选择真实模型与本地网关
│   ├── workbench.mjs            # 在原生新窗口、新对话创建入口初始化默认模型
│   ├── install.mjs              # 安装、备份、还原与原生模型目录生成
│   ├── native.test.mjs          # 路由、所有权与安装恢复回归
│   ├── workbench.test.mjs       # 默认模型初始化及已有对话隔离回归
│   ├── workbench.fixture.mjs    # 新窗口和对话创建的可移植测试夹具
│   ├── build.mjs                # 生成驱动依赖、服务运行器及依赖许可
│   └── vendor.bundle.mjs        # 驱动依赖和内置适配
├── src/
│   ├── app.rs                   # 统一创建依赖、启动恢复与服务生命周期
│   ├── configured_models.rs     # API/账号模型的统一身份、能力与容量视图
│   ├── local_app/               # 原生入口安装、代理、CA 与 Cursor 设置
│   │   ├── cursor_service/      # 工作副本、适配快照和进程生命周期
│   │   ├── native_agent/        # 模型接口和驱动源码管理
│   │   └── update/              # Windows Cursor 更新、预检与恢复
│   ├── api/byok/                # 原生模型网关和独立的 External API
│   ├── api/cursor/              # 模型目录、账户展示及服务 RPC
│   ├── cursor/services/         # 原生目录封装、TAB、Commit 与账户响应
│   ├── cursor/protocol/         # Connect 帧及 Commit 等少量服务记录
│   ├── provider/                # 模型协议、请求记录与流式转发
│   │   └── request_options.rs   # 两条传输路径共用的参数与缓存键规则
│   ├── plugin/                  # 账号插件与 SDK
│   │   ├── registry/            # 授权、资源、目录、调用和管理视图各自分文件
│   │   └── worker/              # Deno 进程通信与宿主网络权限分开
│   ├── model/                   # 模型配置、HTTP 消息与用量类型
│   ├── store/                   # 配置、用量和诊断的 SQLite 存储
│   └── control/                 # 桌面管理 API；state 只接收依赖
│       ├── model_test.rs        # 模型测试执行与取消
│       ├── discovery.rs         # 上游型号发现
│       └── calls.rs             # 当前模型调用记录与来源
├── plugins/build-in/            # 内置账号连接插件
├── prompt/cursor/commit/        # 独立 Commit 功能的中英文提示词
└── migrations/                  # 已应用的数据库结构历史
crates/semble-core/              # 独立搜索研究库；应用已不依赖它
support/benchmarks/semble/       # 搜索基准；不参与 Agent 执行
```

## 启动与接管

```text
Tauri / 独立服务
  → Store + PluginRuntime + ProviderRouter + CursorHarness
  → 本机 HTTP 服务
      ├─ /__byok-api__/api/*        → 桌面配置与统计
      ├─ /__byok-native__/exchange  → 接管包协商与模型绑定
      ├─ /__byok-native__/models/*  → 原生 Agent 专用模型网关
      └─ /byok/v1/*                 → 可单独启停的 External API

开启接管 → 载入适配快照 → 按计划启动服务与网关
                       └─ 受管理安装还需校验 CA、配置原生入口和代理
关闭接管 → 停止适配服务、禁用网关 → 还原受管理的入口、设置与代理
```

新数据目录默认关闭接管。HTTP 服务与按已保存开启意图进行的一次启动恢复由同一生命周期并行驱动。启动恢复不阻塞页面资源、模型管理等独立请求；接管状态查询等待生命周期锁后读取一致快照。退出会等待已开始的恢复收尾，再恢复文件与停止代理，启动恢复不会脱离服务生命周期继续执行。接管开关与退出操作共用串行生命周期锁。状态查询检查证书、原生接入和代理。运行时文件元数据变化后，服务按变更范围复核内容或重新预检；检查成功便更新指纹，失败时报告 degraded。状态查询保持只读，管理接口继续可用。

原生网关使用进程级随机凭据，独立于 External API 的开关和密钥。服务商密钥留在 BYOK 配置或账号插件中，不写进 Cursor 模型目录。备份位于用户数据目录；Cursor 更新替换文件后，不会用旧备份覆盖新版本。

## Cursor 版本管理

可选的版本管理目前支持 Windows x64 稳定渠道的用户安装版，默认关闭。它在现有接管生命周期中协调更新，不接管 Agent 的运行状态。

```text
Cursor                         → Agent 执行、工具、会话、Stop 与 Steer
Cursor 接管包                  → 客户端识别、选模协商、原生工厂与默认模型入口
BYOK 模型网关                  → 模型身份、地址、凭据与传输
BYOK 版本管理
  ├─ 设置所有权                → 暂停编辑器和 Harness 自动更新；关闭时恢复仍由 BYOK 持有的值
  ├─ 检查更新                  → 官方版本发现 → 签名、解包、产品信息与适配预检
  └─ 用户确认安装              → 正常退出 → 官方安装器 → 按原接管意图恢复 → 启动一次
```

检查更新时，宿主用下次启动的适配快照读取候选构建的安装清单，检查计划、选模和模型发现响应，再用相同快照调用原生驱动与工厂。预检进程与正在使用的接管进程分开。正式安装前停止旧服务，安装完成或中断恢复时按已保存的开启意图重新启动服务和代理。更新后的选模由读取了新构建信息的进程处理。

通过预检的官方安装包可以进入安装确认流程。模型、工具、Stop 和 Steer 的行为需在实际 Cursor 中另行验证。开启版本管理后，托管接入依赖当前安装和生效的内置 Harness 设置。托管接入出现问题时，模型、账号管理及 External API 仍独立可用。

更新检查与正式安装分开。下载和预检可取消，正式安装不会因客户端断开或等待超时而被终止。安装期间保存必要的恢复记录，阻止接管切换与重复更新；已安装完毕的版本可继续恢复接管，未完成的安装需用户确认重试。启动不重新覆盖用户手动修改的更新设置，也不自动下载、降级或重试安装。

## 一次 Agent 调用

```text
Cursor 模型菜单
  ← 本机原生模型菜单工厂生成参数与默认值
  ← BYOK 附加路由 ID、显示名称和来源

用户选择 byok:<配置标识> 并提交
  → 已初始化的 Cursor Agent Host
  → 路由模块请求 /models/{id}/exchange，由接管包选模、宿主绑定真实模型
  → Cursor LocalAgentClient + 现有原生 Host 适配器
      ├─ 原生模型家族判断 → 提示词与工具定义
      ├─ 原生会话上下文 / MCP / 权限 / checkpoint
      └─ 原生模型与工具循环
           ├─ 模型 HTTP 请求 → BYOK 网关 → provider / 账号插件 → 服务商
           │                      ← 流式响应 ←────────────────────┘
           ├─ 工具调用 → 原生工具执行与交互 → 结果回到原生循环
           └─ 原生状态保存、工具卡片、编辑审阅与最终回答
```

路由继续传递 Host 原有的 `conversationState`、`resources`、`blobStore`、`checkpointHandler`、`conversationActionManager`、`interactionListener` 与 `mcpTools`。读取私有 API 的调用保留在原扩展上下文中，不新增 API 权限。

每个配置使用单独的网关路径，同名模型可属于不同账号或服务地址。真实模型 ID 进入原生工厂，配置哈希不会被误认为模型家族。菜单参数与模型详情由原生 protobuf 实现序列化，BYOK 不维护 Agent 工具 protobuf 或家族映射表。

原生 Task 的模型选择入口从当前网关路径保留 `byok:` 配置身份，然后由 Cursor 创建并持久化子会话。子 Run 再通过同一路由解析真实模型，父子会话和 generation 标识保持独立；真实模型 ID 继续决定提示词家族。配置身份在子会话创建之前传入，避免子任务误走官方模型通道，或恢复子会话时丢失配置。

```text
父 Run：真实模型用于提示词与模型请求
  → 原生 Task 选择 byok:<配置标识>
  → 原生 Host 创建并持久化子会话
  → 子 Run：独立会话和 generation 标识
      → BYOK 路由解析真实模型 → 网关 → 服务商
      ← 原生模型/工具循环 ← 响应
  ← 原生 Task 回传子任务结果
```

## 原生接入与搜索协议边界

执行循环、工具定义、工具执行、会话与 checkpoint 由安装的 Cursor 提供。BYOK 负责配置身份、服务地址、凭据与协议传输。这种接入依赖对 Cursor 私有运行时的结构定位补丁，并非官方公开扩展 API；入口不匹配时安装失败，升级后的行为仍需回归。

```text
server/
├── native-agent/                         # 原生模型路由接入
│   ├── patch.mjs                        # 定位 Host 与 Task 模型工厂
│   ├── route.cjs                        # 配置 ID 与真实模型 ID 的映射
│   ├── search.cjs                       # 官方搜索优先与服务商降级
│   ├── search-patch.mjs                 # 绑定当前 Host 的原生搜索工厂
│   └── install.mjs                      # 安装、哈希校验与恢复
├── src/                                 # 本地服务与插件宿主
│   ├── api/byok/                        # 模型 HTTP 网关
│   │   ├── protocol.rs                  # 选择原始 Responses 或普通协议投影
│   │   ├── output.rs                    # 输出协议响应及原始 response.* 事件
│   │   └── search.rs                    # 校验原生搜索结果并补齐来源链接
│   └── plugin/                          # 账号插件执行与分发
│       ├── sdk/                         # 插件请求、事件与协议契约
│       └── builtin.rs                   # 内置插件文件嵌入及按版本更新
└── plugins/build-in/                    # 服务商适配
    ├── codex-auth/provider.ts           # Codex Responses 请求
    ├── grok-auth/provider.ts            # xAI 对话和 Responses 请求
    └── antigravity-auth/                # Google Cloud Code 接入
        ├── provider.ts                  # 请求、流读取及错误分类
        └── search.ts                    # Google grounding 与 Responses 搜索结果转换
```

搜索后端选择位于原生接入层。网关的 `search.rs` 和 Google 插件的 `search.ts` 保留为服务商降级路径，不另建搜索服务或 Agent 循环。

```text
Cursor 原生 WebSearch
  → Cursor 原生工具审批
  → 当前 Host 的官方 RunWebSearch（原生认证与传输）
      ├─ 成功 → 原样返回答案和来源
      ├─ 取消 → 结束，不降级
      └─ 不可用、失败或空响应 → 原生辅助 /responses 请求
          → BYOK 网关：能力检查；缺省要求执行搜索
              ├─ 直接 Responses 配置 → 所选服务商
              ├─ Codex 账号 → Codex Responses 后端
              ├─ Grok 账号 → xAI /v1/responses → web_search
              └─ Gemini 账号 → Google Cloud Code → googleSearch
                   ← groundingMetadata + 答案 + 用量
                   → 对应的 Responses 搜索项、答案与引用
  ← 服务商降级路径：搜索完成校验；来源链接补入 output_text
  → Cursor 原生工具结果 → 主 Agent 循环
```

- 官方搜索回调随每个 Host 路由实例传递，不在进程中保存共享客户端。官方成功时不向模型服务商发送搜索请求；原生 private inference 禁止云端工具时直接使用服务商路径。
- 接管开启期间使用原生 Agent Host，并保留原生工作区策略。普通官方模型仍按 Host 的原有决策选择执行路径。关闭接管恢复原始安装文件，重启 Cursor 后恢复原始 Host 启用判断。
- 官方调用失败时仅尝试一次现有服务商搜索；下一次搜索仍优先官方。取消和原生工具审批拒绝不会启动降级，两路均失败时保留两个错误原因。
- Responses 内置工具请求保留原始请求体、签名输入及 `response.*` 事件，不经过普通函数工具的消息投影。账号插件显式声明 `nativeResponses` 后才进入这条路径。
- Grok 将 Cursor 的 `web_search_preview` 名称映射为 xAI 的 `web_search`。普通对话继续使用原有 Chat Completions 通道。
- Gemini 分支限于原生单次文本 WebSearch：将查询交给 `googleSearch`，汇集可能分段返回的 grounding 元数据。只有存在上游搜索证据且正常完成，才产生已完成的搜索项；原始 grounding 元数据、来源与用量均保留。任意 Responses 会话回放、其他内置工具和无法映射的搜索选项会明确报错。
- 对原生非流式辅助搜索，网关在未显式选择工具时补入 `tool_choice: required`，要求响应包含已完成的 `web_search_call` 和非空答案。普通“准备搜索”的文本不算成功。来源仅出现在 annotations 时补入 `output_text`，原始输出项不变。
- Google 的 401/403/429 不再继续尝试其他端点，避免被后续 404 覆盖。取消和中途失败不会被转换成搜索完成。
- `nativeResponses` 是协议接入能力，不代表所有账号和模型都有搜索权限；模型能力、可用性与额度由上游决定。普通 Chat Completions 通道不自动获得搜索能力。

## 状态所有权

| 状态 | 所有者 | 生命周期 |
| --- | --- | --- |
| 模型循环、工具任务、取消与重试 | Cursor 原生运行时 | 当前原生 Run |
| 对话、待办、已读文件、checkpoint、Agent Store | Cursor | 同一会话，按原生机制恢复 |
| 模型路由与网关凭据 | `local_app/` | BYOK 进程及接管状态 |
| 适配源码与生效版本 | `local_app/cursor_service/` | 草稿和已保存快照分别持久化，运行中的服务持有本次启动的版本 |
| 模型、账号、用量与诊断 | BYOK | 本地持久化 |
| 模型目录缓存 | `local_app/native_agent.rs` | 模型配置或运行时变化即失效 |
| 表单草稿与展开状态 | 桌面前端 | 当前编辑过程 |

停止按钮沿原生取消信号关闭模型 HTTP 流，网关同步终止上游连接。模型请求使用原生会话与 generation 标识记录，避免为每个工具往返生成新的会话缓存标识。

关闭接管拒绝后续模型请求，并恢复入口与代理设置；当前任务和进行中的工具交互仍归 Cursor 管理，停止当前运行使用 Cursor 的停止按钮。

普通工具往返不改写历史；摘要由 Cursor 管理。切换模型或重启后，新 Run 使用当前安装的原生工厂。BYOK 不保存另一套 Agent checkpoint，也不承诺替代 Cursor 恢复在途任务。

接管结果分别报告默认模型初始化和 BYOK 搜索适配是否可用。新版 Cursor 缺少对应入口时，核心模型路由仍可用。管理界面提示用户在新对话中手动选择 BYOK 模型，或显示搜索适配不可用。下文描述默认模型能力可用时的行为。

默认模型由 `store/cursor_model.rs` 持久化在现有设置表中，`cursor/services/default_model.rs` 通过原生 `GetDefaultModel` 接口提供稳定的 BYOK 路由 ID。递增更新时间仍供原生设置刷新使用，但不作为新窗口初始化的条件。创建入口通过内部请求头只查询本地覆盖值；未配置时立即保留原生选择，不额外等待官方默认模型接口。

`native-agent/workbench.mjs` 定位原生启动数据加载和新对话创建入口：需要创建新对话时读取配置，必要时等待原生模型目录刷新，再把模型配置交给原生工厂和持久化过程。同步 getter 提前创建的首个空白对话在初始化完成前暂缓提交；模型通过原生 setter 更新，等待期间用户已修改的选择保留。等待状态只属于该新对话，已有对话不受影响。启动加载找到已有对话时不读取或覆盖其模型；显式指定模型、恢复历史、子任务和后台 Agent 保留原生路径。已配置的模型不可用时报告错误，不用 Auto 发送请求。已配置默认模型时，`GetDefaultModelNudgeData` 和独立的 `GetNewChatNudgeParameterizedModelPicker` 都不返回自动切换推荐，避免初始化后再次被覆盖。

```text
新窗口 → 原生读取已有对话
          ├─ 找到已有对话 → 按其模型与参数恢复
          └─ 需要新对话 → GetDefaultModel → 等待模型目录 → 原生创建并保存
新建对话 → 显式模型或恢复状态？
          ├─ 是 → 原生选择
          └─ 否 → GetDefaultModel → 等待模型目录 → 原生创建并保存
```

安装器将 Workbench 入口与两个扩展入口一并备份、写入和恢复，并同步 `product.json` 中的 Workbench 文件校验和；不分发 Cursor 源码，也不改写已存储的对话记录。

上下文窗口由 BYOK 的模型设置统一管理。`store/model_settings.rs` 复用 API 模型的现有字段，并在现有设置表中独立保存账号模型覆盖值；同一个管理 API 服务两种模型。模型目录和原生网关读取同一配置，`native-agent/route.cjs` 在每个 Run 开始时将整数 Token 数传给原生参数，并移除旧会话遗留的 context 参数。进行中的 Run 不被重置，下一轮沿用原会话状态并应用新容量。

接管包在 `cursor-adapter.mjs` 中声明模型查询路径。默认模型编码和目录合并函数可读取匹配的请求路径与消息字节。新增的只读模型查询可映射到 `ModelQuery`，由工作副本的 `modelQuery` 使用公开模型目录和请求字节生成 protobuf 响应。接管期间，运行中的服务进程处理自定义模型 RPC 逻辑，宿主负责路由、模型授权、上游转发和传输封装。路径匹配规则见 [model_rpc.rs](../server/src/cursor/model_rpc.rs)。

目录字段由 `native-agent/adapter/model-picker.mjs` 转换，`native-agent/catalog.mjs` 调用原生工厂并序列化消息。上游声明的思考档位、默认档位和上下文容量进入原生消息，variant 的路由字段保持 BYOK 模型身份，避免被 Workbench 误当作 Auto。原生客户端每轮刷新自己的模型元数据缓存。当新型号的原生传输层省略已选思考档位时，网关只补齐上游明确支持且请求中缺失的值。上下文占用量仍来自原生会话 Token 状态，不在 BYOK 重建估算器。

## 已移除的实现

已删除 `server/src/run/`，以及 `cursor/` 下的 `compile/`、`prompting/`、`tools/`、`checkpoint/`、`conversation/`、`transport/`、`native/`。旧 Node 工具 worker、Agent 提示模板、固定工具快照、Agent 资产提取器和整套 Agent protobuf 也已删除。独立抓包工具 [cursor-capture](../support/cursor-capture/) 使用 [cursor-protocol-extractor](../support/cursor-protocol-extractor/) 生成的 Go 协议包。

旧 Agent 会话及 Cursor RPC 追踪代码、CAS blob 存储、对应 API 和界面已经移除。当前诊断由 CallRecorder 保存模型请求、响应、用量与耗时；调用来源按调用标识区分原生 Agent、External API、Commit 和模型测试，不从原生 generation 标识推断。既有迁移文件及数据库结构保留校验和，本次代码清理不重建或销毁用户数据库；旧表不再作为业务读取路径。

## 其他功能与边界

- Cursor HTTPS 接管列表内的模型与账号接口进入本地 HTTP 路由；其他普通 HTTP/Connect RPC 直接复用 `NetworkClients` 出站，不进入管理路由，也不再使用代理库独立的默认 HTTP 连接池。两条路径共用系统或自定义代理配置、连接缓存失效和响应等待边界。WebSocket Upgrade 与非 Cursor 域名保留原有代理处理。
- 官方转发的连接建立上限为 10 秒、响应头等待上限为 60 秒、响应体无数据上限为 90 秒；持续有数据的响应流没有总时长截断。HTTP/2 连接使用保活探测清理不再响应的连接。超时与流中断明确失败，不自动重试或重复交付响应。
- TAB 默认仍访问官方服务，自定义地址仍由 `cursor/services/tab.rs` 转发。
- Commit 生成仍是独立单次模型调用，使用自己的提交信息模板。
- MCP 的连接、定义和执行由 Cursor 提供。
- WebFetch 使用原生实现；WebSearch 的接入边界见上文。
- 原生图像工具的标准 `/images/generations` 请求可转发到直接配置的 OpenAI 兼容接口；账号插件未提供该辅助接口时明确返回不支持。
- 本地原生运行时与云端 Agent 产品不保证完全一致；新型号的家族识别范围取决于本机 Cursor 版本，不自行改写官方提示词或伪装模型家族。
- 当前真实客户端基线为 Windows Cursor 3.25.6。macOS/Linux、Remote SSH、云端工作区和在途子任务跨进程恢复需独立验收。

构建、恢复与验证步骤见[原生接入维护](../server/native-agent/README.md)。

## 账号模型目录

Google 和 Grok 目录只使用账号接口实际返回的模型，不维护静态补充名单或硬编码型号过滤表。Google 根据 `fetchAvailableModels` 的 `agentModelSorts[].groups[].modelIds` 选择 Agent 菜单条目，并从 `models` 读取元数据；不把同一响应中的 Tab、图片生成等辅助型号全部展示为 Agent 模型。菜单按上游顺序去重，缺失菜单或菜单引用的元数据无效时报错并保留旧目录；有效空菜单清空目录。

Google 将 ID 后缀、显示名称与思考元数据一致的档位归并为一个模型，例如 `gemini-4-carbon` 加 `low`、`medium`、`high`。可选强度只来自本次菜单返回的变体，通过公共模型能力字段提供给原生选择器；默认值优先使用该组中的上游默认型号，否则使用菜单中首次出现的变体。单档位模型只提供该档位；无法可靠识别或与上游基础 ID 冲突的条目保留原型号。组内共享能力采用各档位均可用的容量，插件私有元数据保存强度与实际 ID、输出上限的对应关系。生成与辅助搜索均通过这份映射选择上游 ID，未提供的强度明确报错，不自动替换；搜索响应仍保留用户选择的公共模型身份。

Cloud Code 会根据客户端 User-Agent 中的版本和构建号决定模型可见性。Google 插件统一维护经过验证的客户端标识，模型发现、额度查询和生成请求共用；更新该标识或目录解析时递增插件版本，使已安装的内置插件随应用更新。当前协议标识和端点定义见 `server/plugins/build-in/antigravity-auth/models.ts`，不依赖用户安装 Antigravity。

```text
登录账号 → 上游模型目录 → 插件解析
  ├─ 成功列表 → 宿主整体替换目录 → 原生模型菜单
  │             ├─ 保留仍存在型号的启用设置
  │             └─ 移除已不再返回的型号
  ├─ Google 成功空目录 → 清空该 Provider 的旧目录
  └─ HTTP / 网络 / 格式错误 → 显式报错，保留上次成功目录

用户选择已同步模型与强度 → 插件解析实际上游 ID → 生成或搜索请求
```

有效的空目录与解析失败分开处理；非空但没有有效模型项的异常响应不会清空旧数据。没有账号或凭据无效时报告错误，不返回猜测型号。升级后同步一次模型即可清理旧目录中的静态条目；指向已移除型号的既有选择需重新选择，不自动替换成另一模型。

此前 `gemini-3.7-flash-medium` 被静态目录重新加入，但并未出现在该账号的上游目录，普通请求与搜索均返回 429；使用实际返回的 `gemini-3.8-flash-medium` 后搜索成功。因此，该次 429 不能直接归因为额度耗尽。验证范围与证据见[维护状态](./MAINTENANCE_STATUS.md)。

## 管理界面状态与请求配置

`shell/refresh.ts` 按当前页面加载业务快照，接管开关独立读取状态。概览和 Commit 设置通过 `/api/model-options` 读取已配置模型的选项，保留服务商分组、图标及稳定 ID。此查询只读取插件定义和已保存的目录；账号展示与凭据准备由插件操作触发。首页统计仍由 `features/home/useOverview.ts` 按时间与模型筛选请求。

API 模型与账号模型的身份、上下文覆盖及服务商声明统一经 `configured_models.rs` 解析，Cursor 目录、原生网关与管理接口分别编码各自响应。服务商凭据不进入该元数据视图。

同协议原始转发与 Provider 序列化都调用 `provider/request_options.rs`。参数优先级为调用方显式值 → 用户额外参数 → 表单默认值 → 传输层默认值。模型测试使用同一条配置解析路径，避免预填默认值压过高级参数。Chat 原始转发缺省输出上限使用 max_tokens，序列化路径保持 max_completion_tokens；高优先级层提供任一别名后，不再补入另一别名。额外参数不得替换模型、历史消息、工具、系统指令和 Responses 会话关联字段，保存时和发送前均校验。仅保存的配置参与会话模板展开，调用方显式传入的同名字符串保持原样；模板按原生 conversation_id 展开；GPT 缺省缓存键使用该会话标识，显式缓存键保留。原始 Responses 请求与签名回放仍保持独立通道。调用记录从最终请求体补齐可识别的思考档位，与实际发送值一致。

插件网络请求通过共享 NetworkClients 复用连接。主机白名单、HTTPS、禁止重定向、流大小限制和取消仍由插件宿主执行。资源凭据准备独立于模型请求取消，轮换结果完成持久化后才能用于后续调用。

每个插件按需启动独立的 Deno 进程。最后一次插件操作结束、连续空闲 5 分钟后，进程自动退出，下次使用时由 Rust 网关重新启动。等待浏览器授权、等待流式输出和保存续期凭据都属于使用中。
