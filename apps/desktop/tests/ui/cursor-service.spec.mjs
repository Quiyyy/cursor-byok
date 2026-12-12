import { test, expect } from "./fixture.mjs";
import { createHash } from "node:crypto";
import { readFile, unlink, writeFile } from "node:fs/promises";
import path from "node:path";

const control = "/__byok-api__/api/harness/cursor";
const service = control + "/service";

async function openWorkspace(app) {
  const response = await app.api.post(service + "/workspace", {
    headers: { "content-type": "application/json" }, data: "null",
  });
  expect(response.ok(), await response.text()).toBeTruthy();
  return response.json();
}

async function serviceStatus(app) {
  return (await app.api.get(service)).json();
}

test("the takeover switch requires a trusted local certificate", async ({ page, app }) => {
  await page.goto(app.origin + "/__byok-api__/#/cursor-service");
  const toggle = page.getByRole("switch", { name: "Cursor 接管", exact: true });
  await toggle.click();
  const setup = page.getByRole("dialog", { name: "准备 Cursor 接入" });
  await expect(setup.getByText("本地证书", { exact: true })).toBeVisible();
  await expect(setup.getByRole("button", { name: "初始化 CA", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(setup).toHaveCount(0);
  await expect(toggle).not.toBeChecked();
});

test("the sidebar opens the service workspace and a failed verification preserves its draft", async ({ page, app }) => {
  // Only opening the OS file manager is substituted in this browser test.
  await page.route("**/api/desktop/open-cursor-service", async route => {
    await openWorkspace(app);
    await route.fulfill({ status: 204 });
  });
  await page.goto(`${app.origin}/__byok-api__/#/`);
  const main = page.getByRole("main");
  await page.getByRole("navigation", { name: "主菜单" }).getByRole("link", { name: "适配", exact: true }).click();
  await expect(page).toHaveURL(/#\/cursor-service$/);
  await expect(main.getByRole("heading", { name: "适配", exact: true })).toBeVisible();
  const { managedDriver } = await serviceStatus(app);
  const more = main.getByRole("button", { name: "更多操作", exact: true });
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(main.getByRole("button", { name: "应用修改" })).toHaveCount(0);
  await more.click();
  await expect(more).toHaveAttribute("aria-expanded", "true");
  await expect(main.getByText("兼容驱动 " + managedDriver.version, { exact: true })).toBeVisible();

  const open = main.getByRole("button", { name: "打开服务源码", exact: true });
  const verify = main.getByRole("button", { name: "仅验证", exact: true });
  for (const button of [verify, main.getByRole("button", { name: "应用修改", exact: true })]) {
    await expect(button).toHaveAccessibleDescription(/当前用户权限运行 driver\/.*可信源码/);
  }
  await expect(verify).toBeDisabled();
  await open.click();
  await expect(verify).toBeEnabled();
  const { workspace } = await serviceStatus(app);
  const source = path.join(workspace, "cursor-adapter.mjs");
  await writeFile(source, "// local draft");
  await open.click();
  await verify.click();
  await expect(main.getByRole("alert")).toBeVisible();
  const after = await serviceStatus(app);
  expect(after.customized).toBe(false);
  expect(await readFile(source, "utf8")).toBe("// local draft");
  await expect(verify).toBeEnabled();
});

test("an unreadable selection blocks changes but keeps installation recovery available", async ({ page, app }) => {
  const snapshot = path.join(await openWorkspace(app), "..", "selected.json");
  await writeFile(snapshot, "{");
  const invalid = await serviceStatus(app);
  expect(invalid.selectionError).toBeTruthy();
  await page.goto(app.origin + "/__byok-api__/#/cursor-service");
  const main = page.getByRole("main");
  await expect(main.getByText("无法读取接管状态")).toBeVisible();
  await expect(main.getByRole("alert")).toHaveText(invalid.selectionError);
  await expect(main.getByText("默认适配", { exact: true })).toHaveCount(0);
  await main.getByRole("button", { name: "更多操作" }).click();
  const apply = main.getByRole("button", { name: "应用修改" });
  await expect(apply).toBeDisabled();
  await expect(main.getByRole("button", { name: "恢复默认" })).toBeDisabled();

  // Simulate an outstanding installation and a failure to restore its files.
  const endpoint = "**/api/harness/cursor/service";
  await page.route(endpoint, route => route.request().method() === "GET"
    ? route.fulfill({ json: { ...invalid, recoveryPending: true } })
    : route.fulfill({ status: 409, json: { message: "Restore failed" } }));
  await main.getByRole("button", { name: "重试" }).click();
  await main.getByRole("button", { name: "停止并恢复" }).click();
  await expect(main.getByRole("alert")).toHaveText("Restore failed");

  await page.unroute(endpoint);
  await unlink(snapshot);
  await expect(main.getByText("默认适配", { exact: true })).toBeVisible({ timeout: 8500 });
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(apply).toBeEnabled();
});

test("copying agent instructions prepares the real workspace without opening the file manager", async ({ page, app }) => {
  let copied = "";
  await page.exposeFunction("captureClipboard", text => { copied = text; });
  await page.addInitScript(() => Object.defineProperty(navigator, "clipboard", {
    value: { writeText: text => window.captureClipboard(text) },
  }));
  let fileManagerOpens = 0;
  await page.route("**/api/desktop/open-cursor-service", route => {
    fileManagerOpens++;
    return route.abort();
  });
  expect((await serviceStatus(app)).hasWorkspace).toBe(false);
  await page.goto(`${app.origin}/__byok-api__/#/cursor-service`);
  await page.getByRole("button", { name: "复制 Agent 指令", exact: true }).click();
  await expect.poll(() => copied).toContain("AGENTS.md");
  const { workspace, hasWorkspace, customized } = await serviceStatus(app);
  expect(hasWorkspace).toBe(true);
  expect(customized).toBe(false);
  expect(copied).toContain(workspace);
  expect(copied).toContain("driver/");
  expect(copied).toContain("node byok.cjs activate");
  expect(await readFile(path.join(workspace, "AGENTS.md"), "utf8")).toContain("node byok.cjs activate");
  expect(copied).toContain(app.origin + service);
  expect(copied).toContain('"activate"');
  expect(copied).toContain("当前用户权限");
  expect(fileManagerOpens).toBe(0);
});

test("syncing defaults only updates untouched draft files and lists local conflicts", async ({ page, app }) => {
  const workspace = await openWorkspace(app);
  const marker = path.join(workspace, ".byok-workspace-defaults.json");
  const previous = JSON.parse(await readFile(marker, "utf8"));
  const picker = "model-picker.mjs";
  const driver = "driver/workbench.mjs";
  const bundledPicker = await readFile(path.join(workspace, picker), "utf8");
  const oldPicker = "// previous built-in picker";
  const localDriver = "// user changes to the previous driver";
  // Simulate a BYOK upgrade where both defaults changed and the user edited
  // only the driver. The sync endpoint performs the merge.
  previous[picker] = createHash("sha256").update(oldPicker).digest("hex");
  previous[driver] = createHash("sha256").update("// previous built-in driver").digest("hex");
  await writeFile(marker, JSON.stringify(previous));
  await writeFile(path.join(workspace, picker), oldPicker);
  await writeFile(path.join(workspace, driver), localDriver);
  await page.goto(app.origin + "/__byok-api__/#/cursor-service");
  const main = page.getByRole("main");
  const sync = main.getByRole("button", { name: "同步默认更新", exact: true });
  await main.getByRole("button", { name: "更多操作", exact: true }).click();
  await expect(sync).toBeEnabled();
  await main.getByRole("button", { name: "仅验证", exact: true }).focus();
  await page.keyboard.press("Tab");
  await expect(sync).toBeFocused();
  const hint = page.getByRole("tooltip").filter({ hasText: "保留你的修改" });
  await expect(hint).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(hint).toBeHidden();
  await expect(sync).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(main.getByText("已将 1 个文件同步到草稿，应用后生效。", { exact: true })).toBeVisible();
  await expect(main.getByText("已保留本地修改。请手动合并以下文件。", { exact: true })).toBeVisible();
  await expect(main.getByText(driver, { exact: true })).toBeVisible();
  expect(await readFile(path.join(workspace, picker), "utf8")).toBe(bundledPicker);
  expect(await readFile(path.join(workspace, driver), "utf8")).toBe(localDriver);
  const status = await serviceStatus(app);
  expect(status.customized).toBe(false);
  expect(status.pendingActivation).toBe(false);
  await expect(sync).toBeEnabled();
});

test("the page distinguishes a failed activation from a rollback and a deferred reset", async ({ page, app }) => {
  // The browser fixture has no managed editor. Supply its lifecycle responses.
  const workspace = await openWorkspace(app);
  const state = { ...await serviceStatus(app), customized: true, pid: 5172 };
  const harness = await (await app.api.get(control + "/status")).json();
  await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: {
    ...harness, ca: "ready", integration: "enabled", settings_applied: true, service_pid: state.pid,
  } }));
  await page.route("**/api/harness/cursor/service", route => {
    if (route.request().method() === "POST") {
      const action = route.request().postDataJSON();
      if (action === "check") return route.fulfill({ json: { cursor: { version: "3.33.23" } } });
      if (action === "activate") state.activation = { id: "first", state: "switching" };
      if (action === "builtin") Object.assign(state, { activation: null, customized: false, pendingActivation: true });
    }
    return route.fulfill({ json: state });
  });
  await page.goto(`${app.origin}/__byok-api__/#/cursor-service`);
  const main = page.getByRole("main");
  const verify = main.getByRole("button", { name: "仅验证", exact: true });
  const apply = main.getByRole("button", { name: "应用修改", exact: true });
  const reset = main.getByRole("button", { name: "恢复默认", exact: true });
  const pending = main.getByText("已保存，下次开启接管时生效", { exact: true });
  const takeover = page.getByRole("switch", { name: "Cursor 接管", exact: true });
  const more = main.getByRole("button", { name: "更多操作", exact: true });
  await expect(takeover).toBeChecked();
  await more.click();
  await expect(apply).toBeEnabled();
  await expect(reset).toBeEnabled();
  await expect(main.getByText("本地适配", { exact: true })).toBeVisible();
  await verify.click();
  await expect(main.getByRole("status").filter({ hasText: "3.33.23" })).toBeVisible();
  await expect(takeover).toBeChecked();
  await expect(main.getByRole("button", { name: "停止并恢复" })).toHaveCount(0);
  await apply.click();
  await expect(main.getByText("正在切换适配…", { exact: true })).toBeVisible();
  await expect(apply).toBeDisabled();
  await expect(reset).toBeDisabled();
  state.activation = { id: "first", state: "rolledBack", message: "Start failed for fixture" };
  await expect(main.getByRole("alert")).toContainText("Start failed for fixture");
  await expect(main.getByText("切换失败，已回到原版本", { exact: true })).toBeVisible();
  await expect(main.getByText("新适配已生效", { exact: true })).toHaveCount(0);
  await expect(takeover).toBeChecked();
  await verify.click();
  await expect(main.getByRole("status").filter({ hasText: "3.33.23" })).toBeVisible();
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(main.getByText("切换失败，已回到原版本", { exact: true })).toHaveCount(0);
  state.activation = { id: "retry", state: "failed", message: "Recovery failed for fixture" };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(main.getByRole("alert")).toContainText("Recovery failed for fixture");
  await expect(main.getByText("适配未生效", { exact: true })).toBeVisible();
  await expect(main.getByText("切换失败，已回到原版本", { exact: true })).toHaveCount(0);
  state.activation = { id: "fixed", state: "waiting" };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(main.getByText("当前请求结束后自动切换")).toBeVisible();
  await expect(main.getByRole("button", { name: "复制 Agent 指令" })).toBeDisabled();
  state.activation = { id: "fixed", state: "active" };
  state.pid++;
  await expect(main.getByText("新适配已生效", { exact: true })).toBeVisible();
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(main.getByText("如果修改了原生驱动，可能还需要重启 Cursor。", { exact: true })).toBeVisible();
  await reset.click();
  await expect(takeover).toBeChecked();
  await expect(main.getByText("默认适配", { exact: true })).toBeVisible();
  await expect(reset).toHaveCount(0);
  await expect(pending).toBeVisible();
  await page.reload();
  await expect(pending).toBeVisible();
  await more.click();
  await expect(main.getByText(workspace, { exact: true })).toBeVisible();
  await expect(main.getByRole("button", { name: "打开服务源码", exact: true })).toBeEnabled();
  await expect(verify).toBeEnabled();
});
