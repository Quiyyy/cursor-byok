import { test, expect } from "./fixture.mjs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

const status = {
  supported:true, unsupported_kind:null, unsupported_reason:null, enabled:true, current_version:"3.27.14", current_commit:"old",
  phase:"idle", busy:false, can_cancel:false,
  downloaded_bytes:0, total_bytes:null, candidate:null, error:null, recovery_required:false,
};

test("an unsupported installation shows a localized reason without repeating raw server errors", async ({ page, app }) => {
  const response = await app.api.get("/__byok-api__/api/cursor-update");
  expect(response.ok()).toBeTruthy();
  const { supported, unsupported_kind, unsupported_reason } = await response.json();
  expect(supported).toBe(false);
  expect(unsupported_reason).toBeTruthy();
  const expectedText = process.platform === "win32"
    ? "未找到受支持的 Cursor 安装"
    : "目前仅支持 Windows x64 稳定渠道的用户安装版。";
  expect(unsupported_kind).toBe(process.platform === "win32" ? "not_found" : "platform");

  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await page.getByRole("button", { name: "集成", exact: true }).click();
  await expect(page.getByText(expectedText, { exact: true })).toBeVisible();
  await expect(page.getByText(unsupported_reason, { exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "检查更新", exact: true })).toBeDisabled();
});

test("invalid installation details and unmanaged ready candidates explain the next step", async ({ page, app }) => {
  let current = {
    ...status,
    supported: false,
    unsupported_kind: "invalid",
    unsupported_reason: "Invalid Cursor product metadata: EOF while parsing",
  };
  await page.route("**/api/cursor-update", route => route.fulfill({ json: current }));
  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await page.getByRole("button", { name: "集成", exact: true }).click();
  await expect(page.getByText("无法读取当前 Cursor 安装信息", { exact: true })).toBeVisible();
  await expect(page.getByText(current.unsupported_reason, { exact: true })).toBeVisible();

  current = {
    ...status,
    enabled: false,
    phase: "ready",
    candidate: { id: "unmanaged-candidate", version: "4.1.0", commit: "fixture-build", capabilities: { defaultModel: true, webSearch: true } },
  };
  await page.reload();
  await page.getByRole("button", { name: "集成", exact: true }).click();
  await expect(page.getByText("开启上方的「由 BYOK 管理 Cursor 更新」后即可安装此更新。", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "更新并重启 Cursor", exact: true })).toBeDisabled();
});

test("update checks distinguish an empty result from a failed preflight and allow retry", async ({ page, app }) => {
  await page.setViewportSize({width:820,height:558});
  const reason = "Cursor 4.1.0: unsupported Agent Host structure";
  let current = { ...status };
  await page.route("**/api/cursor-update", route=>route.fulfill({json:current}));
  await page.route("**/api/cursor-update/check", route=>{
    current = current.phase === "failed"
      ? { ...current, phase: "up_to_date", error: null }
      : { ...current, phase: "failed", error: reason };
    return route.fulfill({json:current});
  });
  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await page.getByRole("button",{name:"集成",exact:true}).click();
  await expect(page.getByText("尚无更新检查结果",{exact:true})).toBeVisible();
  await page.getByRole("button",{name:"检查更新",exact:true}).click();
  await expect(page.getByRole("alert").filter({ hasText: reason })).toBeVisible();
  await expect(page.getByRole("button",{name:"更新并重启 Cursor",exact:true})).toHaveCount(0);
  await page.getByRole("button",{name:"检查更新",exact:true}).click();
  await expect(page.getByText("当前没有可用的 Cursor 更新",{exact:true})).toBeVisible();
  await expect(page.getByText(reason, { exact: true })).toHaveCount(0);
});

test("a candidate missing optional search discloses it before confirmation and can still install", async ({ page, app }) => {
  await page.setViewportSize({width:820,height:558});
  let installs=0, polls=0;
  const searchNotice = "此版本的 BYOK 搜索适配不可用。其他模型工具可继续使用。";
  const defaultNotice = "此版本无法自动应用默认模型。新建对话后，请先手动选择 BYOK 模型再发送。";
  const candidate = { id: "fixture-candidate", version: "4.1.0", commit: "fixture-build", capabilities: { defaultModel: true, webSearch: false } };
  let current = { ...status, phase: "ready", candidate };
  await page.route("**/api/cursor-update", route=>{
    if(current.busy && ++polls>1)current={...current,phase:"complete",busy:false,candidate:null,current_version:"4.1.0"};
    return route.fulfill({json:current});
  });
  // Only the OS update boundary is synthetic; exercise the real card, dialogs, and polling store.
  await page.route("**/api/cursor-update/install", route=>{
    expect(route.request().postDataJSON()).toEqual({candidate_id:"fixture-candidate"});installs++;
    current={...current,phase:"installing",busy:true};return route.fulfill({json:current});
  });
  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await page.getByRole("button",{name:"集成",exact:true}).click();
  await expect(page.getByText("安装包已通过签名和接管结构检查，可以安装", {exact:true})).toBeVisible();
  await expect(page.getByText(searchNotice, { exact: true })).toBeVisible();
  await expect(page.getByText(defaultNotice, { exact: true })).toHaveCount(0);
  await page.getByRole("button",{name:"更新并重启 Cursor",exact:true}).click();
  const dialog=page.getByRole("alertdialog",{name:"更新并重启 Cursor",exact:true});
  await expect(dialog).toBeVisible();expect(installs).toBe(0);
  await expect(dialog.getByText(searchNotice, { exact: true })).toBeVisible();
  await expect(dialog.getByText(defaultNotice, { exact: true })).toHaveCount(0);
  await dialog.getByRole("button",{name:"取消",exact:true}).click();expect(installs).toBe(0);
  await page.getByRole("button",{name:"更新并重启 Cursor",exact:true}).click();
  await dialog.getByRole("button",{name:"开始更新",exact:true}).click();
  await expect(page.getByText("正在安装 Cursor 更新…",{exact:true})).toBeVisible();
  await expect(page.getByText("Cursor 更新完成",{exact:true})).toBeVisible();expect(installs).toBe(1);
});

test("Windows managed settings persist and restore user edits without affecting model or external APIs", async ({ page, app }) => {
  test.skip(process.platform!=="win32","Exercises the real Windows settings/process boundary in an isolated directory");
  const settingsFile=path.join(app.appData,"Cursor/User/settings.json");
  await mkdir(path.dirname(settingsFile),{recursive:true});
  const original={"update.mode":"manual","cursor.agentHost.updateMode":"default","editor.fontSize":17};
  await writeFile(settingsFile,JSON.stringify(original));
  await mkdir(app.cursorApp,{recursive:true});
  await writeFile(path.join(app.cursorApp,"product.json"),JSON.stringify({nameShort:"Cursor",target:"user",quality:"stable",version:"4.1.0",commit:"fixture-build"}));
  const pe=Buffer.alloc(70);pe.write("MZ");pe.writeUInt32LE(64,60);pe.write("PE\0\0",64);pe.writeUInt16LE(0x8664,68);
  await writeFile(path.resolve(app.cursorApp,"../../Cursor.exe"),pe);
  await page.setViewportSize({width:820,height:558});
  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await page.getByRole("button",{name:"集成",exact:true}).click();
  const toggle=page.getByRole("switch",{name:"由 BYOK 管理 Cursor 更新",exact:true});
  await toggle.click();
  await page.getByRole("alertdialog").getByRole("button",{name:"取消",exact:true}).click();
  expect(JSON.parse(await readFile(settingsFile,"utf8"))).toEqual(original);
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await page.getByRole("alertdialog").getByRole("button",{name:"确认并应用",exact:true}).click();
  await expect(toggle).toBeChecked();
  expect(JSON.parse(await readFile(settingsFile,"utf8"))).toEqual({...original,"update.mode":"none","update.enableWindowsBackgroundUpdates":false,"cursor.agentHost.updateMode":"none"});
  const unprepared=await app.api.post("/__byok-api__/api/cursor-update/install",{data:{candidate_id:"not-prepared"}});
  expect(unprepared.status()).toBe(400);expect((await unprepared.json()).message).toContain("Check the Cursor update");
  await page.reload();
  await page.getByRole("button",{name:"集成",exact:true}).click();
  await expect(toggle).toBeChecked();
  const takeover=await app.api.put("/__byok-api__/api/harness/cursor/enabled",{data:{enabled:true}});
  expect(takeover.status()).toBe(400);expect((await takeover.json()).message).toContain("trust the CA");
  expect((await app.api.get("/__byok-api__/api/models")).ok()).toBeTruthy();
  expect((await app.api.put("/__byok-api__/api/settings/external-api",{data:{enabled:true,api_key:"isolated-test-key"}})).ok()).toBeTruthy();
  expect((await app.api.get("/byok/v1/models",{headers:{Authorization:"Bearer isolated-test-key"}})).ok()).toBeTruthy();
  const changed=JSON.parse(await readFile(settingsFile,"utf8"));changed["update.mode"]="start";await writeFile(settingsFile,JSON.stringify(changed));
  await toggle.click();
  await page.getByRole("alertdialog").getByRole("button",{name:"确认并应用",exact:true}).click();
  await expect(toggle).not.toBeChecked();
  expect(JSON.parse(await readFile(settingsFile,"utf8"))).toEqual({...original,"update.mode":"start"});
});
