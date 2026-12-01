import type { CursorCapabilities } from "../../shared/api";

export function capabilityNotices(capabilities?: CursorCapabilities | null) {
  const notices: string[] = [];
  if (capabilities?.defaultModel === false) notices.push(t("此版本无法自动应用默认模型。新建对话后，请先手动选择 BYOK 模型再发送。"));
  if (capabilities?.webSearch === false) notices.push(t("此版本的 BYOK 搜索适配不可用。其他模型工具可继续使用。"));
  return notices;
}
