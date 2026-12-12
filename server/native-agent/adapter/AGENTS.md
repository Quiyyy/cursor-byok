# Cursor 适配接口参考

工作副本的 `AGENTS.md` 说明修复和应用流程。本参考可通过管理 API 的 `GET /adapter/reference` 读取 `guide`。下文管理路径均相对于 `/__byok-api__/api/harness/cursor`。

## 服务协议

`service.mjs` 导出同步函数 `dispatch(event)`。工作副本根目录的 JS 运行于独立 QuickJS 环境，只处理 JSON，可相对导入同层 `.mjs`。凭据、模型授权和传输由宿主管理。会话、工具执行、审批和历史归 Cursor 所有。

| 事件 | 输入与返回 |
| --- | --- |
| `plan` | 根据 `protocols`、`installation` 和 `byok-package.json` 的 `declaration` 返回 `{version:2,binding:"native",hostResources:[...]}`。 |
| `check` | 根据安装清单返回 `{ok:true,report:{...}}` 或抛出具体错误。 |
| `start`、`stop` | 就绪或停止后返回 `{ok:true}`。预检带 `dryRun:true`。 |
| `exchange` | 读取 `message` 和公开的 `models`，返回 `{result}`。绑定模型时附加 `select:id`，受管理桥接用 `{method:"select",id}` 选择指定模型。 |
| `providerCatalog` | 将 `models` 编成 Runtime 的发现响应，默认调用同名导出。 |

资源不能超出声明。`["managedInstallation"]` 启用原生驱动、代理和证书流程。`[]` 仅提供模型网关，适用于主动连接的客户端，使用前先关闭 Cursor 版本管理。启用时的计划须与预检一致。安装清单的 `product` 包含版本和 commit，`extensions` 按 ID 提供版本与贡献点名称。

客户端从 `native-agent/connection.json` 读取本次连接地址和凭据，向 `baseUrl + "/exchange"` 发送带 Bearer 授权的 JSON POST。绑定后在同一回环源使用宿主返回的 `model.basePath`。限定单个模型时向 `baseUrl + "/models/" + encodeURIComponent(id) + "/exchange"` 发送消息。不要把凭据交给适配模块。

## 模型接口

`cursor-adapter.mjs` 默认转出 `model-picker.mjs` 和 `structure.mjs` 的定义。响应编码器返回 protobuf 字节数组。`request.path` 不含查询参数，`request.payload` 是请求消息字节。预检检查导出和本地目录编码，依赖请求内容或上游响应的逻辑需用实际样本复测。

| 导出 | 约定 |
| --- | --- |
| `modelRpcAliases` | 将精确的 protobuf POST 路径映射到 `AvailableModels`、`GetUsableModels`、`GetDefaultModel`、`GetDefaultModelNudgeData`、`GetNewChatNudgeParameterizedModelPicker` 或 `ModelQuery`。服务名或方法名需含 Model、Picker 或 Catalog，不能覆盖其他处理器或认证、账号接口。 |
| `modelQuery({request,models})` | 为新增的 `ModelQuery` 生成本地响应，需要处理空目录。仅在原生接管就绪时可用。 |
| `defaultModelRequestFields` | 按默认模型或提示方法声明 varint 字段号路径。例如 `{GetDefaultModel:{menuRevision:[5,1]}}`。 |
| `encodeDefaultModelReply({method,value,original,request})` | 根据原始字节、宿主选定值与请求编码。已提取的 `request.fields` 值按消息顺序组成十进制字符串数组。 |
| `pickerExports`、`modelDiscoveryExports` | 按优先级查找菜单工厂和只读发现函数。保留旧名称，两组不可重叠。 |
| `pickerArguments(model,context)`、`pickerResultPath(model,context)` | 返回参数数组和菜单条目路径。可按 `context.pickerExport` 区分签名。没有动态路径时使用 `pickerEntryPath`。 |
| `providerCatalog(models)`、`modelDiscoveryLists` | 前者编码发现响应，后者用 `path` 和相对条目的 `id` 路径从 Runtime 结果读取 ID，如 `{path:['allModelIds'],id:[]}`。 |
| `decorateModel(value,model)`、`modelDetails(model)` | 分别生成原生菜单和可选模型 JSON。保持配置身份 `cursorId`、变体和已有选择。 |
| `catalogFields`、`encodeCatalogReply({method,pickerExport,entries,original})` | 前者声明 `availableNames`、`availableModels`、`usableModels` 的字段号，后者可按 `entries` 中的 `{cursorId,message}` 重编码本地增量。 |
| `mergeCatalogReply({method,request,local,upstream})` | 可选。合并去掉传输帧的上游和本地字节，返回完整消息。上游不可用时 `upstream` 为空数组。 |
| `updateRequest({version})`、`readUpdate(metadata)` | Windows 官方更新查询返回 `{url}` 发送 GET，或 `{url,body}` 发送 JSON POST。响应转成 `{productVersion,url}`。宿主验证来源与安装包签名。 |

## 原生布局与驱动

`structureFeatures.host` 指定 `turnContexts` 和 `stateNotifications`。`recognizeHostLayout({entry,chunks})` 根据 `controlPairs` 等计数返回 `entry` 或 `lazy-chunk`。Workbench 使用 `combinedAssignments`、`topologyAssignments`、`hostQueries`，由 `recognizeWorkbenchLayout(facts)` 返回 `combined` 或 `split`。证据不足时返回 `null`。

名称可用字符串或 `{name,notation}`，支持 `bare`、`quoted`、`bracket`，实例属性赋值不支持 `quoted`。额外观测在 `workbench.observations` 中声明，每项提供 `{kind,names}`，类型为 `identifier`、`objectKey`、`thisAssignment` 或 `returnMethod`。

`driver/` 中的模块以当前用户权限运行，先审阅再验证。快照包含同层的 `.mjs`、`.cjs` 和 `driver.json`，运行时注入 `vendor.bundle.mjs` 和 `quickjs.bundle.mjs`。安装清单 `requiredFiles` 标明 `host`、`runtime`、`workbench`、`product` 与额外依赖，`numberedChunks` 列出分块目录。修改驱动时保留 ABI 1 的备份与还原约定。

## 本地诊断

- `GET /service/installation` 返回安装清单，`GET /service/reference` 返回默认源码。
- `GET /adapter/structure` 查看默认识别结果，`POST /adapter/structure` 发送 JSON `null` 检查草稿。
- `POST /adapter/check-default-model` 发送 `null` 或 `{"method":"GetDefaultModel","payload":[42,2,8,2]}`，对照字段与响应编码。
- `POST /adapter/check-update` 发送脱敏的更新响应样例，验证转换和来源，不下载安装包。
