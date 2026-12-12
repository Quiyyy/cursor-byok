# 原生 Agent 接入

用户与 Agent 可在同一工作副本维护服务和原生驱动。修复后在该目录运行 `node byok.cjs activate`，由宿主协调切换与失败恢复。操作见[工作副本指南](../cursor-service/AGENTS.md)，模型与服务协议见[适配接口参考](adapter/AGENTS.md)。

| Cursor 更新改变的部分 | 维护位置 |
| --- | --- |
| 用于区分 Host 与 Workbench 布局的名称或语法写法变化 | 编辑 `structureFeatures` 中的名称、引号或方括号写法，或在 `workbench.observations` 添加模型菜单等命名计数。`POST /harness/cursor/adapter/structure` 返回工作副本的观测，安装器独立核验支持的布局。 |
| 模型目录、可选模型、默认模型与选模提示等 RPC 新增或改名 | 在工作副本入口导出 `modelRpcAliases`。完整 POST 路径对应固定的本地处理器，同一份已应用映射供 HTTP 路由和桌面代理使用。可接受的模型查询路径见[方法映射](../src/cursor/model_rpc.rs)。 |
| Host 控制组件位于主入口或延迟分块、Workbench 使用合并式或独立查询式布局 | 工作副本的 [structure.mjs](adapter/structure.mjs)。`GET /harness/cursor/adapter/structure` 在管理 API 下提供当前构建的只读观测。 |
| 模型目录工厂导出名、调用参数、返回布局；模型发现函数改名或发现响应变化 | [工作副本的模型目录模块](adapter/model-picker.mjs) 提供 `pickerExports`、`modelDiscoveryExports` 和 `providerCatalog` 等导出。 |
| 模型菜单字段、可选模型、目录 RPC 增量的消息布局 | 使用 `catalogFields` 调整常规字段号，或用 `encodeCatalogReply` 编码本地 BYOK 模型增量。可用 `mergeCatalogReply` 自定义合并，用 `modelQuery` 处理新增的只读模型 RPC。 |
| 默认模型和新会话提示 RPC 的本地响应及请求版本字段 | `defaultModelRequestFields` 声明需读取的 protobuf 整数路径，`encodeDefaultModelReply` 根据公开值、请求路径和已声明字段编码。默认模型的用户选择与官方转发判定由宿主管理。 |
| Windows 官方更新服务返回的版本和下载地址字段 | 同一份源码的 `updateRequest` 和 `readUpdate`；[更新宿主](../src/local_app/update/package.rs)负责网络、版本判断和安装包来源校验 |
| 接管运行、Stop、Steer、Task 与原生权限 | 工作副本 `driver/` 中的 [route.cjs](route.cjs)、[control-patch.mjs](control-patch.mjs) 与 [patch.mjs](patch.mjs) |
| Workbench 新对话、Host 选择与搜索生命周期 | 工作副本 `driver/` 中的 [workbench.mjs](workbench.mjs) 与 [search-patch.mjs](search-patch.mjs) |
| 客户端 RPC 路由、身份及本地设置、安装布局与恢复 | 宿主的 [Cursor HTTP 接口](../src/api/cursor/handlers.rs)、[本地接入](../src/local_app/mod.rs) 与 [安装器](install.mjs) |

应用启用接管时启用 Cursor Agent Host，并保留原生工作区策略；为 `byok:` 模型选择完整的 `LocalAgentClient`。此目录负责入口、模型路由和搜索后端选择；提示词、工具审批、循环与状态由 Cursor 持有。

`patch.mjs` 同时定位原生 Task 模型选择工厂，`route.cjs` 让该工厂使用当前网关路径中的配置 ID 创建子会话。子任务保存 `byok:` 身份，每个 Run 再解析真实模型；原生提示词家族、工具执行、会话状态及父子运行标识保持各自所有权。普通原生模型不经过这项转换。

```text
patch.mjs           # 结构定位与最小入口改动
route.cjs           # 每个 Run 的模型解析、地址与原生参数传递
control-patch.mjs   # 连接原生动作接收器、注入记录和状态通知
control.test.mjs    # 取消传播、步骤边界投递与后续 Run 隔离回归
search.cjs          # 官方搜索优先，失败时调用现有服务商搜索
search-patch.mjs    # 当前 Host 客户端与原生搜索工厂的绑定
workbench.mjs       # 原生新窗口与新对话的默认模型初始化
adapter/            # 用户可以编辑的模型目录、更新响应源码和 Agent 指南
catalog.mjs         # 调用原生目录工厂并序列化适配器生成的模型描述
install.mjs         # 只读预检、安装、验证、恢复及模型目录序列化
native.test.mjs     # 安装边界、路由与状态所有权回归
workbench.test.mjs  # 新对话默认值、目录等待与已有对话隔离回归
workbench.fixture.mjs # 新窗口和对话创建的合成测试夹具
build.mjs           # 构建运行依赖与第三方许可
driver.json         # 3.x 驱动 ABI、独立版本、安装及观测范围
quickjs.bundle.mjs  # 服务与驱动共用的模块加载器
vendor.bundle.mjs   # 运行依赖及默认适配，不包含 Cursor bundle
```

修改已安装的 `extensions/cursor-agent-host/dist/main.js`、包含原生控制与搜索工厂的 Host 数字分块、`extensions/cursor-local-agent-runtime/dist/main.js` 和 `out/vs/workbench/workbench.desktop.main.js`。两个扩展入口选择原生客户端、导出已有工厂并绑定搜索回调；Workbench 入口启用 Host，并为新建前台对话读取 BYOK 默认模型。实际修改的分块和 `product.json` 的对应校验和随入口一同备份、更新和恢复。

Host 的控制与搜索工厂通过结构定位，不固定分块编号或模块加载器变量名。加载器在模块作用域捕获为唯一别名，避免被原生方法的同名参数或局部变量遮蔽。BYOK Run 先检查接管状态，再沿已安装 Host 的分块依赖加载控制工厂并复用原生接收器；关闭接管后不加载已还原的分块，工厂缺失时明确提示重启 Cursor。普通原生模型不进入这条加载路径。客户端、模型菜单、元数据刷新三个工厂分别按实际导出解析，可位于同一个 Runtime 文件中的不同模块。缺少导出或存在多个提供方时，预检报告对应工厂。

Host 启用补丁识别合并判断和分离拓扑两种结构。对于分离拓扑，仅移除 rollout gate，保留原生 Orbit 限制、private inference 选择及 `isCursorAgentHostEnabled()` 中延迟读取的工作区策略；未知结构仍拒绝安装。版本管理按候选安装包的实际原生结构进行预检。实际运行证据见[维护记录](../../docs/MAINTENANCE_STATUS.md)。

## 运行中的控制消息

`route.cjs` 在模型查询前建立每个 Run 的取消作用域，连接 Host 动作管理器的停止信号，并启动动作消费。`control-patch.mjs` 复用本机原生 mailbox、`RemoteConversationActionManager`、隐私转换和注入状态消息，把接收器传给 `LocalAgentClient` 的原生执行器。普通原生客户端继续使用其原有接收器。

Stop 取消该 Run 的模型查询、请求和工具上下文；Steer 通过原生注入记录在下一步骤边界消费，保持 Host turn/generation 身份，回传送达状态以避免结束后重复排队。Run 结束时结束注入记录、移除停止监听并取消作用域；Host 继续负责关闭动作流和会话持久化。结构不匹配时安装失败，不维护另一套 Agent 循环或注入算法。

macOS Cursor 3.27.14 的本机验证覆盖原生 UI、已安装 Rust 网关与本地 Responses 夹具：停止关闭上游连接并记录 `cancelled`；故意补发的旧尾段未进入下一轮；原生 Read 完成后的请求在同一 generation 内收到 Steer 一次。该验证临时设置 `cursor.agentHost.updateMode=none` 使用内置 Harness。热更新 Harness 可绕过安装目录中的入口；本补丁不修改已签名的热更新模块，该路径不属于本次通过的验证范围。

## 搜索后端

搜索适配可用时，每个 Host 路由实例使用自己的 `managedAgentToolsClient` 和原生 WebSearch 工厂。`route.cjs` 在每个 BYOK Run 中按真实模型 ID 创建官方搜索回调，通过当前 LocalAgentClient 的提供商配置传入原生工具工厂，不复制认证信息或会话状态。

工具获得原生审批后先调用官方搜索。成功的答案和来源直接交回原生工具循环；官方不可用、调用失败或响应为空时，才调用原有 `/responses` 搜索路径，由现有 Codex、Grok、Gemini 适配处理。下一次调用仍优先官方，不永久切换后端。取消不触发降级；两路失败保留各自原因。原生 private inference 配置存在时不绑定官方搜索，继续遵守其禁止向 Cursor 后端发送内容的边界。

## 新对话默认模型

自动选择可用时，新窗口首个对话和手动新建对话都直接读取 `GetDefaultModel`。同步 getter 提前创建的空白对话保留原生对象，默认模型加载后通过原生 setter 应用；加载期间用户已修改的选择不覆盖，该新对话的提交等待初始化结束。原生启动加载找到已有对话时不应用默认值，显式模型、历史恢复、子任务和后台 Agent 保留原生行为。目录尚未包含配置模型时等待原生刷新；仍不可用则报错并阻止该新对话误发 Auto 请求。会话创建、模型参数与记录持久化继续由 Cursor 负责。

## 模型参数与提示词

模型菜单使用本机 Cursor 的 `buildGatewayPickerModels` 生成消息，旧版沿用 `buildBottlerocketPickerModels`。BYOK 使用原生 protobuf 类型补齐明确的服务商思考档位、默认值和窗口容量。`adapter/model-picker.mjs` 补充目录数据和 Workbench 需要的 variant 路由字段，保留真实模型 ID 与提示词家族。默认容量优先采用服务商声明，缺失时使用 BYOK 的 200k 工作预算。

每个 Run 通过实际匹配的原生模型发现函数刷新元数据缓存，默认名为 `fetchLocalProviderModels`。对原生传输层尚不认识的新型号，用户选择的思考档位通过内部请求头传给网关；网关仅在上游声明支持且原生请求未包含该参数时补齐，并移除内部请求头。工具、提示词、计数和执行循环仍归 Cursor 所有。

频繁摘要曾由菜单参数 `200k`、`1m` 引起：原生客户端使用 `parseInt`，分别读成 200 和 1。上下文窗口现由 BYOK 模型设置管理：原生元数据和每轮参数都使用完整整数，旧会话遗留的 context 参数会被当前配置替换。清除覆盖后使用项目默认预算：GPT 1m、Grok 500k，其他模型取服务商声明的容量或 200k。界面、模型目录与网关共用 `model/configuration.rs` 中的规则；其他模型参数仍使用原生工厂，不恢复旧执行路径。

Cursor 3.25.6 的原生工厂将 `grok-4.6` 映射到 Composer Matterhorn / `cursor-0226`，将 GPT 5.4 映射到 Codex 家族。这是本机实现的行为，不能仅凭 Composer 身份描述判定 BYOK 选错模型。该版本尚未识别的新型号使用其原生通用行为。

## 构建与检查

```sh
node server/native-agent/build.mjs
node server/native-agent/build.mjs --check
node --test server/native-agent/*.test.mjs
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

CI 可移植测试不需要安装 Cursor。真实客户端验证使用独立安装副本、独立 BYOK 数据目录和独立 Cursor 用户目录。设置非空的 `CURSOR_APP_DIR` 可让 BYOK 始终使用指定的 `resources/app` 目录。

未指定时，Windows 在启动时先查当前用户、再查本机的卸载注册表。候选安装须包含主程序 `Cursor.exe` 和接管所需的 `resources/app/resources/helpers/node.exe`，且 `resources/app/product.json` 中的产品标识须匹配 Cursor。遇到无效候选会继续查找。没有匹配项时使用 `%LOCALAPPDATA%\Programs\cursor\resources\app`。macOS 和 Linux 继续使用各自的默认安装位置。

## 安装与恢复

安装器先准备核心模型路由、控制通道和模型目录。默认模型初始化与 BYOK 搜索适配分别检测。无法定位其中一项时，安装器略过该项改动，并在安装结果中返回对应能力。默认模型能力缺失时，新对话需要用户手动选模；搜索适配缺失时保留 Cursor 原有搜索行为。核心入口不匹配、文件校验或备份失败仍会中止安装。实际写入与恢复使用同一份文件清单。

已安装状态保存实际应用的文件摘要与控制通道加载的同组依赖。文件元数据未变化时复用上次结论。仅清单内文件的元数据变化时，只读核对已安装内容、依赖和备份。其余数字分块发生增删或变化时，再用已核验的原始文件和当前分块重新执行核心预检。核验期间文件再次变化时，下次读取重新检查。只读检查不会修复安装。

首次生成补丁时，Host、独立控制分块和 Local Agent Runtime 各解析一次。各项修改使用原文件的偏移量，定位完成后统一写入。Host 在声明路由类的 webpack 工厂内解析变量绑定。Workbench 只解析相关调用点。

版本管理的 `check` 复用相同转换，在解包副本中只读检查原生元数据、模型序列化和客户端工厂；`verify` 核对安装后的补丁及原始备份与预检文件一致。Windows 使用 Cursor 自带的 Node helper 执行这些操作。预检不运行实际 Agent，不能替代模型、工具、Stop 和 Steer 验收；预检范围与更新流程见[维护指南](../../MAINTAINING.md#检查-cursor-更新兼容性)。

`native-agent/installations/` 保存按安装位置区分的清单和原始文件。恢复时只处理哈希仍等于本应用补丁的文件，不覆盖 Cursor 更新产生的新文件。`native-agent/connection.json` 包含本地网关凭据，应保留在用户数据目录。

桌面接管在此目录内为每个安装位置保留一份 `native-bundles.json`。再次开启时，安装器重新定位控制分块，在原生源文件、补丁版本和桥接目录匹配时复用 Host 与 Runtime 的转换结果。Workbench 和产品校验值按当前文件重新生成。缓存缺失或损坏时会重新计算，关闭接管的还原流程只依赖原始备份和安装清单。

关闭接管首先禁用路由，再恢复文件与代理设置；正常退出也执行恢复。意外退出后的清单用于下一次启动恢复或重新接管。入口改动需要重启对应 Cursor 进程。

版本管理存在未完成的官方安装记录时，退出仅禁用路由和清理代理，不在安装中途还原文件；待更新恢复流程确认实际安装状态后再处理入口。

## 验证范围

参数修复的隔离测试完成两轮、8 次真实模型请求，没有摘要；所有相邻请求保持完整历史前缀，并发送 `reasoning_effort: high`。

完整桌面应用验证包含真实 Grok 和 GPT 通道、连续对话、原生待办合并，以及 GPT 家族 `ReadFile → ApplyPatch → ReadFile` 的确定性协议夹具。夹具验证原生执行器和数据格式，不代表真实 GPT 模型质量测试。完成状态见[维护记录](../../docs/MAINTENANCE_STATUS.md)。

历史本机证据位于忽略目录 `target/native-route-probe/`。2026-11-13 的 Windows Cursor 3.28.7 接管、Stop 和 Steer 验收见[维护记录](../../docs/MAINTENANCE_STATUS.md)，脱敏摘要位于 `target/cursor-3-28-probe/verification.json`。不要将请求上下文、安装备份、账号信息、测试数据库或密钥提交到仓库。私有入口仍需随升级回归，但不再同步维护 Agent 提示词、工具定义或执行逻辑。
