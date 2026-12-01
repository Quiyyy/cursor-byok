import { test, expect } from "./fixture.mjs";

test("recover an expired account from its model catalog without deleting it or losing model edits", async ({ page, app }) => {
  const account = { id: "saved", displayName: "Fixture account", state: { status: "invalid" }, metrics: [], createdAtMs: 1 };
  const model = { id: "plugin:fixture/demo", modelId: "demo", displayName: "Demo model", enabled: false, providerId: "models", pluginId: "fixture" };
  const plugin = {
    id: "fixture", name: "Grok fixture", version: "1", icon: "",
    providers: [{ id: "models", pluginId: "fixture", displayName: "Fixture", configured: true, hasModels: true, resourceType: "account", models: [model] }],
    resources: [{ type: "account", displayName: "Accounts", add: [{ id: "device", type: "oauth2.0", displayName: "Fixture login" }],
      canRefresh: true, actions: [], resources: [account] }],
  };
  let target;
  let removed = false;
  let finishRefresh;
  const refreshResponse = new Promise(resolve => { finishRefresh = resolve; });
  await page.route("**/api/plugins", route => route.fulfill({ json: [plugin] }));
  await page.route("**/api/plugins/runtime", route => route.fulfill({ json: { state: "ready" } }));
  await page.route("**/resources/account/saved", route => { removed = route.request().method() === "DELETE"; return route.abort(); });
  await page.route("**/resources/account/saved/refresh", async route => {
    await refreshResponse;
    await route.fulfill({ status: 204 });
  });
  await page.route("**/resources/account/add/device/begin*", route => {
    target = new URL(route.request().url()).searchParams.get("resource_id");
    return route.fulfill({ json: { sessionId: "device-test", userCode: null, verificationUrl: "https://example.test/fixture", pollIntervalMs: 1000, expiresAtMs: Date.now() + 60000 } });
  });
  await page.route("**/api/desktop/open-external-url", route => route.fulfill({ status: 204 }));
  await page.route("**/plugins/oauth/device-test", route => route.fulfill({ status: 204 }));
  await page.route("**/plugins/oauth/device-test/poll", route => {
    account.state = { status: "ready" };
    return route.fulfill({ json: { status: "completed", added: 0, updated: 1 } });
  });
  await page.goto(`${app.origin}/__byok-api__/#/providers`);
  await page.getByRole("button", { name: "模型目录", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Grok fixture", exact: true });
  await settings.locator("label").filter({ hasText: "Demo model" }).click();
  await settings.getByRole("button", { name: "管理账号", exact: true }).click();
  await settings.getByRole("button", { name: "重新授权", exact: true }).click();
  const login = page.getByRole("dialog", { name: "重新授权 Fixture account" });
  await login.getByRole("button", { name: "开始登录", exact: true }).click();
  await expect.poll(() => target).toBe("saved");
  await expect(login).toHaveCount(0);
  await expect(settings.getByText("可用", { exact: true })).toBeVisible();
  await settings.getByRole("button", { name: "刷新账号" }).click();
  await expect(settings.getByRole("button", { name: "正在刷新…" })).toBeDisabled();
  finishRefresh();
  await expect(page.getByText("账号状态已刷新", { exact: true })).toBeVisible();
  await settings.getByRole("button", { name: /模型目录/ }).click();
  await expect(settings.getByRole("checkbox", { name: "Demo model" })).toBeChecked();
  await expect(settings.getByRole("button", { name: "保存模型选择" })).toBeEnabled();
  expect(removed).toBe(false);
});
