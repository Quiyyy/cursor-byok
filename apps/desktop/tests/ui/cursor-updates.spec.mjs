import { test, expect } from "./fixture.mjs";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { createServer } from "node:http";
import { once } from "node:events";

const status = {
  supported:true, unsupported_kind:null, unsupported_reason:null, enabled:true, current_version:"3.27.14", current_commit:"old",
  phase:"idle", busy:false, can_cancel:false,
  downloaded_bytes:0, total_bytes:null, candidate:null, error:null, recovery_required:false,
};

// Keep one real model request open while the user edits and applies a replacement.
async function duringModelStream(app, key, edit) {
  const started = Promise.withResolvers();
  const resume = Promise.withResolvers();
  let calls = 0;
  const upstream = createServer(async (req, res) => {
    calls++;
    req.resume();
    res.writeHead(200, { "content-type": "text/event-stream" });
    const chunk = (content, finish_reason = null) => "data: " + JSON.stringify({
      id: "live", object: "chat.completion.chunk", model: "stream-test",
      choices: [{ index: 0, delta: { content }, finish_reason }],
    }) + "\n\n";
    res.write(chunk("before-save"));
    started.resolve();
    await resume.promise;
    res.end(chunk("after-save", "stop") + "data: [DONE]\n\n");
  });
  upstream.listen(0, "127.0.0.1");
  await once(upstream, "listening");
  try {
    const model = {
      type: "openai", model_id: "stream-test", display_name: "Live stream",
      base_url: "http://127.0.0.1:" + upstream.address().port + "/v1",
      openai_endpoint: "/v1/chat/completions", api_key: "fixture", tooltip_data: "test",
    };
    const created = await app.api.post("/__byok-api__/api/models", { data: { models: [model] } });
    expect(created.ok(), await created.text()).toBeTruthy();
    const [registered] = await created.json();
    const id = encodeURIComponent("byok:" + registered.model_hash);
    const reply = app.api.post("/__byok-native__/models/" + id + "/v1/chat/completions", {
      headers: { authorization: "Bearer " + key },
      data: { model: model.model_id, messages: [{ role: "user", content: "hello" }], stream: true },
    });
    await Promise.race([
      started.promise,
      reply.then(response => { throw new Error("Stream ended before edits: " + response.status()); }),
    ]);
    await edit();
    resume.resolve();
    const response = await reply;
    const body = await response.text();
    expect(response.ok(), body).toBeTruthy();
    expect(body).toMatch(/before-save[\s\S]*after-save/);
    expect(calls).toBe(1);
  } finally {
    resume.resolve();
    upstream.closeAllConnections();
    await new Promise(resolve => upstream.close(resolve));
  }
}

test("a package-owned model session starts and stops from the normal switch without a managed editor", async ({page,app}) => {
  const control="/__byok-api__/api/harness/cursor";
  const opened=await app.api.post(control+"/service/workspace",{headers:{"content-type":"application/json"},data:"null"});
  expect(opened.ok()).toBeTruthy();
  await writeFile(path.join(await opened.json(),"service.mjs"),`
    export function dispatch(event) {
      if(event.type==="plan")return {version:2,binding:"native",hostResources:[]};
      if(event.type==="exchange")return {result:event.message.request,select:event.message.id};
      return {ok:true};
    }
  `);
  await page.goto(app.origin+"/__byok-api__/#/cursor-service");
  await page.getByRole("button",{name:"更多操作",exact:true}).click();
  await page.getByRole("button",{name:"应用修改",exact:true}).click();
  await expect(page.getByRole("button",{name:"恢复默认",exact:true})).toBeVisible();
  await expect(page.getByText("已保存，下次开启接管时生效", {exact:true})).toBeVisible();
  const toggle=page.getByRole("switch",{name:"Cursor 接管",exact:true});
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked","true");
  const live=await (await app.api.get(control+"/status")).json();
  expect(live.integration).toBe("enabled");
  expect(live.ca).toBe("not_required");
  expect(live.proxy_url).toBeNull();
  const connection=JSON.parse(await readFile(path.join(app.directory,"native-agent/connection.json"),"utf8"));
  const url="/__byok-native__/exchange";
  const id="byok:"+app.model.model_hash;
  const options={headers:{authorization:"Bearer "+connection.apiKey},data:{request:"choose",id}};
  expect((await app.api.post(url,{data:options.data})).status()).toBe(401);
  const exchange=await app.api.post(url,options);
  expect(exchange.ok(),await exchange.text()).toBeTruthy();
  expect((await exchange.json()).model.id).toBe(id);
  expect((await app.api.post(url,{...options,data:{id:"byok:missing"}})).status()).toBe(400);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked","false");
  expect((await app.api.post(url,options)).status()).toBe(403);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("the sidebar opens the service workspace and a failed verification preserves its draft", async ({ page, app }) => {
  const endpoint = "/__byok-api__/api/harness/cursor/service";
  // Only opening the OS file manager is substituted in this browser test.
  await page.route("**/api/desktop/open-cursor-service", async route => {
    const response = await app.api.post(endpoint + "/workspace", {
      headers: {"content-type":"application/json"}, data:"null",
    });
    expect(response.ok(), await response.text()).toBeTruthy();
    await route.fulfill({status:204});
  });
  await page.goto(`${app.origin}/__byok-api__/#/`);
  const main = page.getByRole("main");
  await page.getByRole("navigation", { name: "主菜单" }).getByRole("link", { name: "适配", exact: true }).click();
  await expect(page).toHaveURL(/#\/cursor-service$/);
  await expect(main.getByRole("heading", { name: "适配", exact: true })).toBeVisible();
  const selectedDriver=(await (await app.api.get(endpoint)).json()).managedDriver;
  const more = main.getByRole("button", { name: "更多操作", exact: true });
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(main.getByRole("button", { name: "应用修改" })).toHaveCount(0);
  await more.click();
  await expect(more).toHaveAttribute("aria-expanded", "true");
  await expect(main.getByText("兼容驱动 " + selectedDriver.version, { exact: true })).toBeVisible();

  const open = main.getByRole("button", { name: "打开服务源码", exact: true });
  const verify = main.getByRole("button", { name: "仅验证", exact: true });
  for (const button of [verify, main.getByRole("button", { name: "应用修改", exact: true })]) {
    await expect(button).toHaveAccessibleDescription(/当前用户权限运行 driver\/.*可信源码/);
  }
  await expect(verify).toBeDisabled();
  await open.click();
  await expect(verify).toBeEnabled();
  const {workspace} = await (await app.api.get(endpoint)).json();
  expect(await readFile(path.join(workspace, "driver", "install.mjs"), "utf8")).toContain("install");
  const source = path.join(workspace, "cursor-adapter.mjs");
  await writeFile(source, "// local draft");
  await open.click();
  await verify.click();
  await expect(main.getByRole("alert")).toBeVisible();
  const after = await (await app.api.get(endpoint)).json();
  expect(after.customized ?? after.local).toBe(false);
  expect(await readFile(source, "utf8")).toBe("// local draft");
  await expect(verify).toBeEnabled();
});

test("an Agent can activate a new package after a stream without using the desktop switch", async ({page,app})=>{
  const base="/__byok-api__/api/harness/cursor";
  const response=await app.api.post(base+"/service/workspace",{headers:{"content-type":"application/json"},data:"null"});
  expect(response.ok()).toBeTruthy();
  const file=path.join(await response.json(),"service.mjs");
  const source=rev=>`export function dispatch(event){
    if(event.type==="plan")return {version:2,binding:"native",hostResources:[]};
    if(event.type==="exchange")return {result:${JSON.stringify(rev)}};
    return {ok:true};
  }`;
  const status=async()=> (await app.api.get(base+"/status")).json();
  const selection=async()=> (await app.api.get(base+"/service")).json();
  await writeFile(file,source("first"));
  await page.goto(app.origin+"/__byok-api__/#/cursor-service");
  const postService=action=>app.api.post(base+"/service",{data:JSON.stringify(action),headers:{"content-type":"application/json"}});
  const toggle=page.getByRole("switch",{name:"Cursor 接管",exact:true});
  // A saved-only selection must still leave a disabled integration disabled.
  expect((await postService("apply")).ok()).toBeTruthy();
  expect((await status()).integration).toBe("disabled");
  await page.reload();
  await toggle.click();
  await expect(toggle).toBeChecked();
  const firstPid=(await status()).service_pid;
  const conn=JSON.parse(await readFile(path.join(app.directory,"native-agent/connection.json"),"utf8"));
  const live=async()=>{
    const r=await app.api.post("/__byok-native__/exchange",{headers:{authorization:"Bearer "+conn.apiKey},data:{}});
    expect(r.ok(),await r.text()).toBeTruthy();
    return (await r.json()).result;
  };
  expect(await live()).toBe("first");
  await duringModelStream(app, conn.apiKey, async () => {
    await writeFile(file,"this is not a module!");
    expect((await postService("activate")).ok()).toBe(false);
    expect((await selection()).pendingActivation).toBe(false);
    expect((await status()).service_pid).toBe(firstPid);

    await writeFile(file,source("second"));
    const response=await postService("activate");
    expect(response.ok(),await response.text()).toBeTruthy();
    expect((await response.json()).activation.state).toBe("waiting");
    await expect(page.getByText("当前请求结束后自动切换", { exact:true })).toBeVisible({timeout:8500});
    expect((await status()).service_pid).toBe(firstPid);
  });
  await expect(page.getByText("新适配已生效", {exact:true})).toBeVisible({timeout:8500});
  await expect(page.getByRole("button",{name:"更多操作",exact:true})).toHaveAttribute("aria-expanded","false");
  const secondPid=(await status()).service_pid;
  expect(secondPid).not.toBe(firstPid);
  expect(await live()).toBe("second");
  expect((await selection()).pendingActivation).toBe(false);
  // Restoring the default would acquire installation privileges on next startup.
  const escalation=await app.api.post(base+"/service",{data:JSON.stringify("builtin"),headers:{"content-type":"application/json"}});
  expect(escalation.status()).toBe(409);
  expect((await status()).service_pid).toBe(secondPid);

  // The original API remains available for deliberately deferring an activation.
  await writeFile(file,source("third"));
  expect((await postService("apply")).ok()).toBeTruthy();
  expect((await selection()).pendingActivation).toBe(true);
  expect((await app.api.put(base+"/enabled",{data:{enabled:true}})).ok()).toBeTruthy();
  expect((await status()).service_pid).toBe(secondPid);
  expect(await live()).toBe("second");
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();
  expect(await live()).toBe("third");
  expect((await selection()).pendingActivation).toBe(false);
  await toggle.click();
  await expect(toggle).not.toBeChecked();
});

test("copying agent instructions prepares the real workspace without opening the file manager", async ({ page, app }) => {
  const endpoint = "/__byok-api__/api/harness/cursor/service";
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
  expect((await (await app.api.get(endpoint)).json()).hasWorkspace).toBe(false);
  await page.goto(`${app.origin}/__byok-api__/#/cursor-service`);
  await page.getByRole("button", { name: "复制 Agent 指令", exact: true }).click();
  await expect.poll(() => copied).toContain("AGENTS.md");
  const { workspace, hasWorkspace, customized, local } = await (await app.api.get(endpoint)).json();
  expect(hasWorkspace).toBe(true);
  expect(customized ?? local).toBe(false);
  expect(copied).toContain(workspace);
  expect(copied).toContain("driver/");
  expect(copied).not.toContain("NATIVE.md");
  expect(copied).toContain("node byok.cjs activate");
  expect(await readFile(path.join(workspace, "AGENTS.md"),"utf8")).toContain("node byok.cjs activate");
  expect(await readFile(path.join(workspace, "byok.cjs"),"utf8")).toContain("activate");
  expect(copied).toContain(app.origin + endpoint);
  expect(copied).toContain('"activate"');
  expect(copied).toContain("当前用户权限");
  expect(fileManagerOpens).toBe(0);
});

test("syncing defaults only updates untouched draft files and lists local conflicts", async ({ page, app }) => {
  const endpoint = "/__byok-api__/api/harness/cursor/service";
  const prepared = await app.api.post(endpoint + "/workspace", {
    headers: { "content-type": "application/json" }, data: "null",
  });
  expect(prepared.ok(), await prepared.text()).toBeTruthy();
  const workspace = await prepared.json();
  const marker = path.join(workspace, ".byok-workspace-defaults.json");
  const previous = JSON.parse(await readFile(marker, "utf8"));
  const picker = "model-picker.mjs";
  const driver = "driver/workbench.mjs";
  const bundledPicker = await readFile(path.join(workspace, picker), "utf8");
  const oldPicker = "// previous built-in picker";
  const localDriver = "// user changes to the previous driver";
  // Simulate a BYOK upgrade where both defaults changed and the user edited
  // only the driver. The normal sync endpoint performs the merge.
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
  const status = await (await app.api.get(endpoint)).json();
  expect(status.customized).toBe(false);
  expect(status.pendingActivation).toBe(false);
  await expect(sync).toBeEnabled();
});

test("a running takeover can verify and apply changes, then restore defaults and keep an existing draft", async ({ page, app }) => {
  const api = "/__byok-api__/api/harness/cursor";
  const prepared = await app.api.post(api + "/service/workspace", {
    headers: { "content-type": "application/json" }, data: "null",
  });
  expect(prepared.ok(), await prepared.text()).toBeTruthy();
  const draft = await (await app.api.get(api + "/service")).json();
  const file = path.join(draft.workspace, "model-picker.mjs");
  const oldEdit = await readFile(file, "utf8") + "\n// My existing draft\n";
  await writeFile(file, oldEdit);
  const harness = await (await app.api.get(api + "/status")).json();
  // The browser fixture has no Cursor installation. Supply the host's lifecycle
  // responses and start with an older host's already-applied snapshot and user edits.
  const actions = [];
  let enabled = true;
  let local = true;
  let legacyStatus = true;
  let pendingActivation = false;
  let activation;
  await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: {
    ...harness, ca: "ready", integration: enabled ? "enabled" : "disabled",
    settings_applied: enabled, service_pid: enabled ? 5172 : null,
  } }));
  await page.route("**/api/harness/cursor/service", route => {
    if (route.request().method() === "GET") return route.fulfill({ json: {
      ...draft, local, customized: legacyStatus ? undefined : local,
      pid: enabled ? 5172 : null, pendingActivation, activation,
    } });
    const action = route.request().postDataJSON();
    actions.push(action);
    if (action === "check") return route.fulfill({ json: { binding: "native", cursor: { version: "3.33.23" } } });
    if (action === "restore") enabled = false;
    if (action === "activate") { activation = {id:"first",state:"switching"}; legacyStatus = false; }
    if (action === "builtin") { activation = undefined; local = false; pendingActivation = true; }
    return route.fulfill({ json: { ...draft, local, customized: local, pid: 5172, pendingActivation, activation } });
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
  await expect(main.getByRole("button", { name:"停止并恢复" })).toHaveCount(0);
  await apply.click();
  await expect(main.getByText("正在切换适配…", { exact:true })).toBeVisible();
  await expect(apply).toBeDisabled();
  await expect(reset).toBeDisabled();
  activation = {id:"first",state:"rolledBack",message:"Start failed for fixture"};
  await expect(main.getByRole("alert")).toContainText("Start failed for fixture");
  await expect(main.getByText("切换失败，已回到原版本", { exact:true })).toBeVisible();
  await expect(main.getByText("新适配已生效", { exact:true })).toHaveCount(0);
  await expect(takeover).toBeChecked();
  await verify.click();
  await expect(main.getByRole("status").filter({ hasText: "3.33.23" })).toBeVisible();
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(main.getByText("切换失败，已回到原版本", { exact:true })).toHaveCount(0);
  activation = {id:"retry",state:"failed",message:"Recovery failed for fixture"};
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(main.getByRole("alert")).toContainText("Recovery failed for fixture");
  await expect(main.getByText("适配未生效", { exact:true })).toBeVisible();
  await expect(main.getByText("切换失败，已回到原版本", { exact:true })).toHaveCount(0);
  activation = {id:"fixed",state:"active"};
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(main.getByText("新适配已生效", { exact:true })).toBeVisible();
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(main.getByText("如果修改了原生驱动，可能还需要重启 Cursor。", { exact: true })).toBeVisible();
  await expect(main.getByText(/重启 BYOK/)).toHaveCount(0);
  await reset.click();
  await expect(takeover).toBeChecked();
  await expect(main.getByText("默认适配", { exact: true })).toBeVisible();
  await expect(reset).toHaveCount(0);
  await expect(pending).toBeVisible();
  await page.reload();
  await expect(pending).toBeVisible();
  await more.click();
  await expect(main.getByText(draft.workspace, { exact: true })).toBeVisible();
  await expect(main.getByRole("button", { name: "打开服务源码", exact: true })).toBeEnabled();
  await expect(verify).toBeEnabled();
  expect(await readFile(file, "utf8")).toBe(oldEdit);
  expect(actions).toEqual(["check", "activate", "check", "builtin"]);
});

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
