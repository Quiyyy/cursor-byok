# 修复 Cursor 适配

1. 在本目录复现问题，保留已有修改。验证会以当前用户权限运行 `driver/`，先审阅代码。
2. 修好后直接运行 **`node byok.cjs activate`**。BYOK 会预检并等待当前请求结束，再切换版本。
3. 核对结果，复查原问题。说明实际验证到哪一步。不要手动开关接管、重启 Cursor 或擅自调用付费模型。

`active` 表示适配已切换，`saved` 表示接管已关闭，仅保存。`rolledBack` 已回滚，`failed` 需检查错误。命令中断时用 `node byok.cjs status` 查询，等待中的任务不要重复提交。

## 改哪里

- 模型菜单与发现 → `model-picker.mjs`
- 模型 RPC、默认模型与更新 → `cursor-adapter.mjs`
- 结构识别与原生接入 → `structure.mjs`、`driver/`
- 协商与启停 → `service.mjs`、`byok-package.json`

按需运行 `node byok.cjs guide` 查接口、`node byok.cjs installation` 查构建、`node byok.cjs reference 文件名` 查默认源码。不要修改命令本身、Cursor 安装或 BYOK 数据。
