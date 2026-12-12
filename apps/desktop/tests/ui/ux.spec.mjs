import { test, expect } from "./fixture.mjs";
import { createServer } from "node:http";

test("takeover shows the pending operation until the server confirms the switch", async ({ page, app }) => {
  const status = enabled => ({ ca: "ready", integration: enabled ? "enabled" : "disabled", settings_applied: enabled });
  const checking = Promise.withResolvers();
  await page.route("**/api/harness/cursor/status", async route => {
    await checking.promise;
    await route.fulfill({ json: status(false) });
  });
  const requests = [Promise.withResolvers(), Promise.withResolvers()];
  await page.route("**/api/harness/cursor/enabled", async route => {
    const enabled = route.request().postDataJSON().enabled;
    await requests[enabled ? 0 : 1].promise;
    await route.fulfill({ json: status(enabled) });
  });
  await page.goto(`${app.origin}/__byok-api__/#/models`);
  const toggle = page.getByRole("switch", { name: "Cursor 接管", exact: true });
  await expect(page.getByText("正在检查接入", { exact: true })).toBeVisible();
  await expect(toggle).toBeDisabled();
  checking.resolve();
  for (const [i, label] of ["正在开启接管…", "正在关闭接管…"].entries()) {
    await toggle.click();
    await expect(page.getByText(label, { exact: true }).first()).toBeVisible();
    await expect(toggle).toBeDisabled();
    await expect(toggle).toBeChecked({ checked: i === 1 });
    requests[i].resolve();
    await expect(toggle).toBeChecked({ checked: i === 0 });
    await expect(toggle).toBeEnabled();
  }
});

test("optional Cursor features can be unavailable while takeover stays enabled", async ({ page, app }) => {
  let enabled = false;
  const harness = () => ({
    ca: "ready",
    integration: enabled ? "enabled" : "disabled",
    settings_applied: enabled,
    capabilities: enabled ? { defaultModel: false, webSearch: false } : null,
  });
  await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: harness() }));
  await page.route("**/api/harness/cursor/enabled", route => {
    enabled = route.request().postDataJSON().enabled;
    return route.fulfill({ json: harness() });
  });
  await page.goto(`${app.origin}/__byok-api__/#/models`);
  await page.getByRole("button", { name: "设为默认", exact: true }).click();
  await expect(page.getByRole("button", { name: "默认模型", exact: true })).toBeVisible();

  const toggle = page.getByRole("switch", { name: "Cursor 接管" });
  await toggle.click();
  await expect(toggle).toBeChecked();
  await expect(page.getByText(/接管已就绪。如果当前窗口看不到 BYOK 模型，请保存工作后重启 Cursor。.*此版本无法自动应用默认模型/)).toBeVisible();
  await expect(page.locator("[data-degraded]")).toHaveCount(0);
  await expect(page.getByText("手动选模", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "默认 · 手动选模", exact: true })).toBeVisible();

  await page.getByRole("button", { name: "查看接入说明" }).click();
  const dialog = page.getByRole("dialog", { name: "Cursor 接入说明" });
  await expect(dialog.getByText("正常生效")).toBeVisible();
  await expect(dialog.getByText("此版本无法自动应用默认模型。新建对话后，请先手动选择 BYOK 模型再发送。")).toBeVisible();
  await expect(dialog.getByText("此版本的 BYOK 搜索适配不可用。其他模型工具可继续使用。")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "重新应用接管" })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "初始化 CA" })).toHaveCount(0);
});

test("degraded takeover preserves a known manual default-model requirement", async ({ page, app }) => {
  await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: {
    ca: "ready", integration: "degraded", settings_applied: false,
    capabilities: { defaultModel: false, webSearch: true },
  } }));
  await page.goto(`${app.origin}/__byok-api__/#/models`);
  await expect(page.getByRole("button", { name: "查看接入诊断" })).toBeVisible();
  await page.getByRole("button", { name: "设为默认", exact: true }).click();
  await expect(page.getByText("已保存默认模型。此版本需要在新对话中手动选择模型。", { exact: true })).toBeVisible();
  const saved = page.getByRole("button", { name: "默认 · 手动选模", exact: true });
  await expect(saved).toBeVisible();
  await saved.click();
  await expect(page.getByRole("button", { name: "设为默认", exact: true })).toBeVisible();
});

for (const takeoverEnabled of [false, true]) {
  test(`failed model tests keep quick start unverified with takeover ${takeoverEnabled ? "on" : "off"}`, async ({ page, app }) => {
    await page.setViewportSize({ width: 820, height: 558 });
    // Control only OS integration status; model testing and overview data use the real server.
    await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: {
      ca: "ready", integration: takeoverEnabled ? "enabled" : "disabled", settings_applied: takeoverEnabled,
    } }));
    await page.goto(`${app.origin}/__byok-api__/#/models`);
    await page.getByRole("button", { name: "测试", exact: true }).click();
    await expect(page.getByRole("button", { name: "测试失败", exact: true })).toBeVisible();
    const overview = await (await app.api.get("/__byok-api__/api/overview")).json();
    expect(overview.metrics.failed_calls).toBe(1);
    expect(overview.metrics.successful_calls).toBe(0);

    await page.getByRole("link", { name: "概览", exact: true }).click();
    // Reload also proves that the result is derived from persisted calls, not a local test badge.
    await page.reload();
    await expect(page.getByRole("radio", { name: "30 天", exact: true })).toBeEnabled();
    await expect(page.getByText("快速开始", { exact: true })).toBeVisible();
    await expect(page.getByText("建议验证", { exact: true })).toBeVisible();
    await expect(page.getByText("已验证", { exact: true })).toHaveCount(0);
    await page.getByRole("button", { name: "不再提示", exact: true }).click();
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
    await page.reload();
    await expect(page.getByRole("radio", { name: "30 天", exact: true })).toBeEnabled();
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
  });
}

test("quick start uses unfiltered successful calls and updates after clearing statistics", async ({ page, app }) => {
  await page.setViewportSize({ width: 820, height: 558 });
  const upstream = createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.end([
      { type: "response.output_text.delta", delta: "ok" },
      { type: "response.completed", response: { status: "completed", output: [] } },
    ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));
  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, { data: {
      ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1`,
    } });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    let enabled = false;
    const status = () => ({ ca: "ready", integration: enabled ? "enabled" : "disabled", settings_applied: enabled });
    await page.route("**/api/harness/cursor/status", route => route.fulfill({ json: status() }));
    await page.route("**/api/harness/cursor/enabled", route => {
      enabled = route.request().postDataJSON().enabled;
      return route.fulfill({ json: status() });
    });
    await page.goto(`${app.origin}/__byok-api__/#/models`);
    await page.getByRole("button", { name: "测试", exact: true }).click();
    await expect(page.getByRole("button", { name: /通过 ·/ })).toBeVisible();
    const overview = await (await app.api.get("/__byok-api__/api/overview")).json();
    expect(overview.metrics.successful_calls).toBe(1);
    expect(overview.metrics.failed_calls).toBe(0);
    const created = await app.api.post("/__byok-api__/api/models", { data: { models: [{
      type: "openai", display_name: "Unused model", model_id: "unused-test",
      base_url: "http://127.0.0.1:1/v1", api_key: "fixture", tooltip_data: "test",
    }] } });
    expect(created.ok()).toBeTruthy();
    await page.getByRole("link", { name: "概览", exact: true }).click();
    await page.reload();
    await expect(page.getByText("已验证", { exact: true })).toBeVisible();
    await expect(page.getByText("未开启", { exact: true })).toBeVisible();
    const picker = page.getByRole("button", { name: /^筛选项：模型，/ });
    await picker.click();
    await page.getByRole("option", { name: /Unused model/ }).click();
    await page.keyboard.press("Escape");
    const callCount = page.getByRole("region", { name: "调用统计", exact: true }).getByRole("article").first();
    await expect(callCount).toContainText("0");
    await expect(page.getByText("已验证", { exact: true })).toBeVisible();
    await expect(page.getByText("建议验证", { exact: true })).toHaveCount(0);
    await page.getByRole("switch", { name: "Cursor 接管", exact: true }).click();
    await expect(page.getByRole("switch", { name: "Cursor 接管", exact: true })).toBeChecked();
    await expect(page.getByRole("status").filter({ hasText: "请保存工作后重启 Cursor" })).toBeVisible();
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
    await picker.click();
    await page.getByRole("option", { name: /Unused model/ }).click();
    await page.keyboard.press("Escape");
    await expect(callCount).toContainText("1");
    await page.getByRole("button", { name: "自定义", exact: true }).click();
    await page.getByPlaceholder("如：2026-08-23 09:00、1小时前").fill("2020-01-01 00:00");
    await page.getByPlaceholder("如：现在、2026-08-23 18:00").fill("2020-01-02 00:00");
    await page.getByRole("button", { name: "应用", exact: true }).click();
    await expect(callCount).toContainText("0");
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
    await page.getByRole("button", { name: "自定义", exact: true }).click();
    await page.getByRole("button", { name: "刷新", exact: true }).click();
    await expect(page.getByRole("radio", { name: "30 天", exact: true })).toBeEnabled();
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
    await page.reload();
    await expect(page.getByRole("radio", { name: "30 天", exact: true })).toBeEnabled();
    await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);

    // Clearing persisted evidence must invalidate both the chart and onboarding queries.
    await page.getByRole("link", { name: "设置", exact: true }).click();
    await page.getByRole("button", { name: "数据", exact: true }).click();
    await page.getByRole("button", { name: "清理存储空间", exact: true }).click();
    await page.getByRole("button", { name: "清理范围", exact: true }).click();
    await page.getByRole("option", { name: "清理全部统计数据", exact: true }).click();
    await page.getByRole("button", { name: "确认清理", exact: true }).click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect.poll(async () => (await (await app.api.get("/__byok-api__/api/overview")).json()).metrics.successful_calls).toBe(0);
    await page.getByRole("link", { name: "概览", exact: true }).click();
    await expect(page.getByText("建议验证", { exact: true })).toBeVisible();
  } finally {
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test("save and test preserves row test badge without duplicate PUT and flat mode drag handle never overlaps title", async ({ page, app }) => {
  await page.setViewportSize({ width: 820, height: 558 });
  let putCount = 0;
  await page.route(/\/__byok-api__\/api\/models\/[^/]+$/, async route => {
    if (route.request().method() === "PUT") putCount += 1;
    const response = await route.fetch();
    await route.fulfill({ response });
  });
  await page.route(/\/__byok-api__\/api\/models\/[^/]+\/test\/[^/]+$/, async route => {
    await route.fulfill({
      status: 200,
      json: {
        duration_ms: 180,
        first_valid_response_ms: 60,
        output_tokens: 12,
        tokens_per_second: 42.5,
        tokens_estimated: false,
        output: "ok",
      },
    });
  });

  await page.goto(`${app.origin}/__byok-api__/#/models`);
  await page.getByRole("button", { name: "编辑连接", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "编辑模型", exact: true });
  await expect(dialog).toBeVisible();
  await dialog.getByPlaceholder("留空使用模型名称").fill("Renamed model");
  await dialog.getByRole("button", { name: "保存并测试", exact: true }).click();
  await expect(dialog.getByText("速度：42.5 tokens/s", { exact: true })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "关闭", exact: true })).toBeVisible();
  expect(putCount).toBe(1);

  await dialog.getByRole("button", { name: "保存", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(putCount).toBe(1);
  await expect(page.getByRole("button", { name: /通过 · 42\.5 tokens\/s/ })).toBeVisible();

  await page.getByRole("button", { name: "更多", exact: true }).first().click();
  await page.getByRole("menuitemradio", { name: "平铺与排序", exact: true }).click();
  const handle = page.getByRole("button", { name: "拖动排序", exact: true });
  const title = page.getByText("Renamed model", { exact: true });
  await expect(handle).toBeVisible();
  await expect(title).toBeVisible();
  const handleBox = await handle.boundingBox();
  const titleBox = await title.boundingBox();
  expect(handleBox && titleBox && handleBox.x + handleBox.width <= titleBox.x + 1).toBeTruthy();
});

test("overview toolbar model filter applies directly to range and annual activity at 820x558", async ({ page, app }) => {
  await page.setViewportSize({ width: 820, height: 558 });
  const overviewQueries = [];
  page.on("request", request => {
    if (request.url().includes("/__byok-api__/api/overview?")) {
      overviewQueries.push(new URL(request.url()).searchParams);
    }
  });

  await page.goto(`${app.origin}/__byok-api__/#/`);
  const picker = page.getByRole("button", { name: /^筛选项：模型，/ });
  await expect(picker).toBeVisible();
  await picker.click();
  await page.getByRole("option", { name: /Acceptance model/ }).click();
  await page.keyboard.press("Escape");

  const expectedHashes = JSON.stringify([app.model.model_hash]);
  await expect.poll(() => overviewQueries.some(params => params.get("model_hashes") === expectedHashes && !params.has("bucket_ms"))).toBeTruthy();
  await expect.poll(() => overviewQueries.some(params => params.get("model_hashes") === expectedHashes && params.get("bucket_ms") === "86400000")).toBeTruthy();
});

test("the home model filter works without loading management pages or account details", async ({ page, app }) => {
  const paths = [];
  await page.addInitScript(() => localStorage.setItem("byok.onboarding.dismissed", "1"));
  page.on("request", req => paths.push(new URL(req.url()).pathname.replace("/__byok-api__/api", "")));
  await page.goto(app.origin + "/__byok-api__/#/");
  await expect(page.getByRole("heading", { name: "Token 用量", exact: true })).toBeVisible();
  expect(paths).not.toContain("/model-options");
  await page.getByRole("button", { name: /^筛选项：模型，/ }).click();
  await expect(page.getByRole("option", { name: /Acceptance model/ })).toBeVisible();
  expect(paths).toContain("/model-options");
  await page.keyboard.press("Escape");
  for (const detail of ["/plugins", "/plugins/runtime", "/models", "/model-settings", "/settings/cursor-model", "/settings/ports", "/settings/observability"]) {
    expect(paths).not.toContain(detail);
  }
  await page.getByRole("link", { name: "模型", exact: true }).click();
  await expect(page.getByText("Acceptance model", { exact: true }).first()).toBeVisible();
  expect(paths).toContain("/settings/cursor-model");
  expect(paths).not.toContain("/plugins");
  await page.getByRole("link", { name: "插件", exact: true }).click();
  await expect.poll(() => paths.includes("/plugins/runtime")).toBe(true);
});

test("calls table fits inside 820x558 without clipping and supports source filter, row click, and settings jump", async ({ page, app }) => {
  await page.setViewportSize({ width: 820, height: 558 });
  const sampleCall = {
    source: "commit",
    call_id: "call-ux-1",
    run_id: "run-1",
    conversation_id: "conv-1",
    model_hash: app.model.model_hash,
    provider_type: "openai",
    provider_url: "http://127.0.0.1:1/v1/responses",
    request_type: "responses",
    request_url: "/v1/responses",
    model_id: "gpt-test",
    display_name: "Acceptance model",
    reasoning_effort: "medium",
    fast: false,
    status: "failed",
    finish_reason: "error",
    created_at_ms: Date.now() - 5_000,
    ttfb_ms: 120,
    ttft_ms: null,
    ttfr_ms: null,
    duration_ms: 340,
    input_tokens: 128,
    output_tokens: 0,
    total_tokens: 128,
    cache_read_tokens: 0,
    cache_write_tokens: 0,
    reasoning_tokens: 0,
    message_count: 2,
    tool_count: 0,
    http_status: 429,
    error_kind: "upstream",
    error_message: "Rate limit exceeded",
    detailed: false,
  };
  await page.route(/\/__byok-api__\/api\/llm-calls\?limit=200$/, async route => {
    await route.fulfill({ status: 200, json: [sampleCall] });
  });
  await page.route(/\/__byok-api__\/api\/llm-calls\/call-ux-1$/, async route => {
    await route.fulfill({ status: 200, json: { call: sampleCall, request: null, response_chunks: [] } });
  });

  await page.goto(`${app.origin}/__byok-api__/#/calls`);
  await expect(page.getByRole("columnheader", { name: "Token", exact: true })).toBeInViewport({ ratio: 1 });
  await expect(page.getByRole("columnheader", { name: "操作", exact: true })).toBeInViewport({ ratio: 1 });
  await expect(page.getByText("Rate limit exceeded", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: "筛选", exact: true }).click();
  await page.getByRole("button", { name: "调用来源", exact: true }).click();
  await page.getByRole("option", { name: "External API", exact: true }).click();
  await expect(page.getByText("没有匹配的调用记录", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: "调用来源", exact: true }).click();
  await page.getByRole("option", { name: "Commit", exact: true }).click();
  await page.getByRole("cell", { name: /Acceptance model/ }).click();

  const detailDialog = page.getByRole("dialog", { name: "Acceptance model", exact: true });
  await expect(detailDialog).toBeVisible();
  await expect(detailDialog.getByText("概览与状态", { exact: true })).toBeVisible();
  await detailDialog.getByRole("tab", { name: "请求", exact: true }).click();
  await detailDialog.getByRole("button", { name: "前往系统设置", exact: true }).click();
  await expect(page).toHaveURL(/#\/settings$/);
});

test("overview matches the preview navigation and chart layout at both desktop sizes", async ({ page, app }) => {
  await page.addInitScript(() => localStorage.setItem("byok.onboarding.dismissed", "1"));
  await page.goto(`${app.origin}/__byok-api__/#/`);
  const nav = page.getByRole("navigation", { name: "主菜单" });
  await expect(nav.getByRole("link")).toHaveText(["概览", "调用", "模型", "插件", "适配"]);
  const currentPage = nav.getByRole("link", { name: "概览", exact: true });
  await expect(currentPage).toHaveAttribute("aria-current", "page");
  const labelColor = await currentPage.evaluate((link) => getComputedStyle(link).color);
  await expect(currentPage.locator("svg")).toHaveCSS("color", labelColor);
  const ranges = page.getByRole("radiogroup", { name: "概览时间范围" });
  await expect(ranges.getByRole("radio")).toHaveText(["1 小时", "24 小时", "7 天", "30 天"]);
  await expect(ranges.getByRole("radio", { name: "30 天" })).toBeChecked();
  const title = page.getByRole("heading", { name: "Token 用量" });
  const legendItem = page.getByRole("button", { name: "缓存读取", exact: true });
  for (const [width, height] of [[820, 558], [1280, 800]]) {
    await page.setViewportSize({ width, height });
    await expect(page.getByRole("main").locator('a[href$="/cursor-service"]')).toHaveCount(0);
    const [navItem, takeover, settings, heading, legend] = await Promise.all([
      nav.getByRole("link").last(), page.getByRole("switch", { name: "Cursor 接管" }),
      page.getByRole("link", { name: "设置" }), title, legendItem,
    ].map((item) => item.boundingBox()));
    expect(takeover.y).toBeGreaterThan(navItem.y + navItem.height);
    expect(settings.y).toBeGreaterThan(takeover.y);
    expect(Math.abs(heading.y + heading.height / 2 - legend.y - legend.height / 2)).toBeLessThan(2);
  }
  await nav.getByRole("link", { name: "适配", exact: true }).click();
  await expect(page).toHaveURL(/#\/cursor-service$/);
  await expect(nav.getByRole("link", { name: "适配", exact: true })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("heading", { name: "适配", exact: true })).toBeVisible();
});

test("calls page refreshes via SSE without 2-second idle polling", async ({ page, app }) => {
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });

  const releaseUpstream = Promise.withResolvers();
  const upstreamHit = Promise.withResolvers();
  const upstream = createServer((request, response) => {
    request.resume();
    upstreamHit.resolve();
    void releaseUpstream.promise.then(() => {
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.end([
        { type: "response.output_text.delta", delta: "ok" },
        { type: "response.completed", response: { status: "completed", output: [] } },
      ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
    });
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));

  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, {
      data: { ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1` },
    });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    const updatedModel = await updated.json();

    let listRequests = 0;
    let sseRequests = 0;
    page.on("request", request => {
      const url = new URL(request.url());
      if (url.pathname === "/__byok-api__/api/llm-calls") listRequests += 1;
      if (url.pathname === "/__byok-api__/api/llm-calls/events") sseRequests += 1;
    });

    await page.goto(`${app.origin}/__byok-api__/#/calls`);
    await expect(page.getByText("暂无调用记录", { exact: true })).toBeVisible();
    await expect.poll(() => sseRequests).toBeGreaterThanOrEqual(1);
    // Allow the initial post-open handshake refresh to settle before measuring idle behavior.
    await page.waitForTimeout(250);
    const baselineRequests = listRequests;

    // Wait longer than the legacy 2-second polling interval while idle; SSE must not poll.
    await page.waitForTimeout(2_600);
    expect(listRequests).toBe(baselineRequests);

    // Trigger a live call on the server; CallsPage must update automatically via SSE.
    const testCallPromise = app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/sse-live-1`);
    await upstreamHit.promise;
    await expect(page.getByText("进行中", { exact: true })).toBeVisible();

    releaseUpstream.resolve();
    const testCallResponse = await testCallPromise;
    expect(testCallResponse.ok(), await testCallResponse.text()).toBeTruthy();
    await expect(page.getByText("成功", { exact: true })).toBeVisible();
    expect(errors).toEqual([]);
  } finally {
    releaseUpstream.resolve();
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test("home page keeps default charts visible and skips redundant unfiltered overview queries", async ({ page, app }) => {
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });

  const overviewRequests = [];
  page.on("request", request => {
    const url = new URL(request.url());
    if (url.pathname === "/__byok-api__/api/overview") {
      overviewRequests.push({ hasQuery: url.search.length > 0, bucketMs: url.searchParams.get("bucket_ms") });
    }
  });

  // Case 1: onboarding dismissed skips unfiltered full-history query while rendering default charts.
  await page.goto(`${app.origin}/__byok-api__/#/models`);
  await page.evaluate(() => localStorage.setItem("byok.onboarding.dismissed", "1"));
  overviewRequests.length = 0;
  await page.goto(`${app.origin}/__byok-api__/#/`);
  await expect(page.getByRole("region", { name: "调用统计", exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Token 用量", exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "活跃度", exact: true })).toBeVisible();
  await expect(page.locator("[aria-label='过去一年的 Token 用量日历'] canvas")).toBeVisible();
  await expect.poll(() => overviewRequests.some(req => req.hasQuery && !req.bucketMs)).toBeTruthy();
  await expect.poll(() => overviewRequests.some(req => req.bucketMs === "86400000")).toBeTruthy();
  expect(overviewRequests.filter(req => !req.hasQuery)).toHaveLength(0);

  // Case 2: onboarding not dismissed, but filtered 30d overview already proves a successful call.
  const upstream = createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.end([
      { type: "response.output_text.delta", delta: "ok" },
      { type: "response.completed", response: { status: "completed", output: [] } },
    ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));
  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, {
      data: { ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1` },
    });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    const updatedModel = await updated.json();
    const callRes = await app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/home-unfiltered-skip`);
    expect(callRes.ok(), await callRes.text()).toBeTruthy();

    await page.route("**/api/harness/cursor/status", route => route.fulfill({
      json: { ca: "ready", integration: "disabled", settings_applied: false },
    }));
    await page.evaluate(() => localStorage.removeItem("byok.onboarding.dismissed"));
    overviewRequests.length = 0;
    await page.reload();
    await expect(page.getByText("已验证", { exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: "Token 用量", exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: "活跃度", exact: true })).toBeVisible();
    expect(overviewRequests.filter(req => !req.hasQuery)).toHaveLength(0);
    expect(errors).toEqual([]);
  } finally {
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test("lazy kept-alive routes preserve state, lazy-load settings categories, and re-render home charts cleanly", async ({ page, app }) => {
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });

  const settingsApiPaths = [];
  page.on("request", request => {
    const url = new URL(request.url());
    if (url.pathname.startsWith("/__byok-api__/api/settings/")) {
      settingsApiPaths.push(url.pathname);
    }
  });

  await page.addInitScript(() => localStorage.setItem("byok.onboarding.dismissed", "1"));
  await page.goto(`${app.origin}/__byok-api__/#/`);
  await expect(page.getByRole("heading", { name: "Token 用量", exact: true })).toBeVisible();
  await expect(page.locator("[aria-label='过去一年的 Token 用量日历'] canvas")).toBeVisible();

  // Mutate HomePage state before navigating away.
  await page.getByRole("radio", { name: "7 天", exact: true }).click();
  await expect(page.getByRole("radio", { name: "7 天", exact: true })).toBeChecked();

  // Navigate to lazy CallsPage and mutate filter state.
  await page.getByRole("link", { name: "调用", exact: true }).click();
  await expect(page.getByRole("heading", { name: "调用", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "筛选", exact: true }).click();
  const searchInput = page.getByRole("textbox", { name: "搜索模型、错误或调用 ID", exact: true });
  await searchInput.fill("keepalive-filter-token");

  // Wait past keepalive-for-react's 200ms Activity hide delay so HomePage disposes canvas instances.
  await page.waitForTimeout(350);

  // Navigate to lazy SettingsPage and verify category-specific endpoints are deferred until visited.
  settingsApiPaths.length = 0;
  await page.getByRole("link", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "通用", exact: true })).toHaveAttribute("aria-current", "page");
  await page.waitForTimeout(150);
  expect(settingsApiPaths).not.toContain("/__byok-api__/api/settings/storage/statistics");
  expect(settingsApiPaths).not.toContain("/__byok-api__/api/settings/proxy");
  expect(settingsApiPaths).not.toContain("/__byok-api__/api/settings/tab");

  await page.getByRole("button", { name: "网络", exact: true }).click();
  await expect.poll(() => settingsApiPaths.includes("/__byok-api__/api/settings/proxy")).toBeTruthy();
  await expect.poll(() => settingsApiPaths.includes("/__byok-api__/api/settings/tab")).toBeTruthy();

  await page.getByRole("button", { name: "数据", exact: true }).click();
  await expect.poll(() => settingsApiPaths.includes("/__byok-api__/api/settings/storage/statistics")).toBeTruthy();

  // Return to CallsPage and verify filter state survived KeepAlive.
  await page.getByRole("link", { name: "调用", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "搜索模型、错误或调用 ID", exact: true })).toHaveValue("keepalive-filter-token");

  // Return to HomePage and verify both filter state and re-initialized canvases render cleanly.
  await page.getByRole("link", { name: "概览", exact: true }).click();
  await expect(page.getByRole("radio", { name: "7 天", exact: true })).toBeChecked();
  const tokenCanvas = page.getByRole("heading", { name: "Token 用量", exact: true }).locator("xpath=ancestor::section[1]").locator("canvas").first();
  const calendarCanvas = page.locator("[aria-label='过去一年的 Token 用量日历'] canvas").first();
  await expect(tokenCanvas).toBeVisible();
  await expect(calendarCanvas).toBeVisible();
  await expect.poll(async () => {
    const [a, b] = await Promise.all([tokenCanvas.boundingBox(), calendarCanvas.boundingBox()]);
    return Boolean(a && b && a.width > 100 && a.height > 40 && b.width > 100 && b.height > 40);
  }).toBeTruthy();
  expect(errors).toEqual([]);
});

test("settings network tab fetches proxy and tab settings once each without self-cancellation", async ({ page, app }) => {
  let proxyRequests = 0;
  let tabRequests = 0;
  const tabSeen = Promise.withResolvers();
  const releaseTab = Promise.withResolvers();

  await page.route("**/__byok-api__/api/settings/proxy", async route => {
    proxyRequests += 1;
    const response = await route.fetch();
    await route.fulfill({ response });
  });
  await page.route("**/__byok-api__/api/settings/tab", async route => {
    tabRequests += 1;
    tabSeen.resolve();
    await releaseTab.promise;
    const response = await route.fetch();
    await route.fulfill({ response });
  });

  await page.goto(`${app.origin}/__byok-api__/#/settings`);
  await expect(page.getByRole("heading", { name: "设置", exact: true })).toBeVisible();
  expect(proxyRequests).toBe(0);
  expect(tabRequests).toBe(0);

  await page.getByRole("button", { name: "网络", exact: true }).click();
  // Proxy resolves while tab is still in flight; resolving proxy must NOT cancel and re-fetch tab.
  await expect(page.getByText("默认", { exact: true })).toBeVisible();
  await tabSeen.promise;
  releaseTab.resolve();
  await expect(page.getByText("官方直连", { exact: true })).toBeVisible();
  await page.waitForTimeout(150);
  expect(proxyRequests).toBe(1);
  expect(tabRequests).toBe(1);
});

test("home onboarding card stays visible without unmounting during refresh and transient refresh failure", async ({ page, app }) => {
  await page.route("**/api/harness/cursor/status", route => route.fulfill({
    json: { ca: "ready", integration: "disabled", settings_applied: false },
  }));

  await page.goto(`${app.origin}/__byok-api__/#/`);
  await expect(page.getByText("快速开始", { exact: true })).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();
  await page.getByText("快速开始", { exact: true }).evaluate((el) => { el.dataset.mountedBeforeRefresh = "1"; });

  // Hold the next refresh in flight and fail it transiently; onboarding must neither unmount nor vanish.
  let intercepted = 0;
  const refreshInFlight = Promise.withResolvers();
  const releaseRefresh = Promise.withResolvers();
  await page.route(/\/__byok-api__\/api\/overview(\?.*)?$/, async route => {
    intercepted += 1;
    refreshInFlight.resolve();
    await releaseRefresh.promise;
    await route.fulfill({ status: 503, json: { message: "Temporary overview failure" } });
  });

  await page.getByRole("button", { name: "自定义", exact: true }).click();
  await page.getByRole("button", { name: "刷新", exact: true }).click();
  await refreshInFlight.promise;
  await expect(page.locator("[data-mounted-before-refresh='1']")).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();

  releaseRefresh.resolve();
  await expect(page.getByText("Temporary overview failure", { exact: true }).first()).toBeVisible();
  await expect(page.locator("[data-mounted-before-refresh='1']")).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();
  expect(intercepted).toBeGreaterThanOrEqual(1);

  // Subsequent healthy refresh keeps the same onboarding card mounted without flashing.
  await page.unroute(/\/__byok-api__\/api\/overview(\?.*)?$/);
  await page.getByRole("button", { name: "自定义", exact: true }).click();
  await page.getByRole("button", { name: "刷新", exact: true }).click();
  await expect(page.getByRole("radio", { name: "30 天", exact: true })).toBeEnabled();
  await expect(page.locator("[data-mounted-before-refresh='1']")).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();
});

test("calls page initial SSE open catches a call completed before subscription established", async ({ page, app }) => {
  const upstream = createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.end([
      { type: "response.output_text.delta", delta: "ok" },
      { type: "response.completed", response: { status: "completed", output: [] } },
    ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));

  const sseIntercepted = Promise.withResolvers();
  const releaseSse = Promise.withResolvers();
  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, {
      data: { ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1` },
    });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    const updatedModel = await updated.json();

    await page.route("**/__byok-api__/api/llm-calls/events", async route => {
      sseIntercepted.resolve();
      await releaseSse.promise;
      await route.continue();
    });

    await page.goto(`${app.origin}/__byok-api__/#/calls`);
    await expect(page.getByText("暂无调用记录", { exact: true })).toBeVisible();
    await sseIntercepted.promise;

    // Complete a call strictly BEFORE the server creates the SSE broadcast subscription.
    const completed = await app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/before-sse-open`);
    expect(completed.ok(), await completed.text()).toBeTruthy();

    // Once the initial EventSource handshake opens, CallsPage must refresh and display the completed call.
    releaseSse.resolve();
    await expect(page.getByText("成功", { exact: true })).toBeVisible({ timeout: 3_000 });
  } finally {
    releaseSse.resolve();
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test("calls page updates continuously under sustained SSE bursts with slow list responses", async ({ page, app }) => {
  const upstream = createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.end([
      { type: "response.output_text.delta", delta: "ok" },
      { type: "response.completed", response: { status: "completed", output: [] } },
    ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));

  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, {
      data: { ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1` },
    });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    const updatedModel = await updated.json();

    let slowList = false;
    let inFlight = 0;
    let maxInFlight = 0;
    let slowListRequests = 0;
    await page.route(/\/__byok-api__\/api\/llm-calls\?limit=200$/, async route => {
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      if (slowList) slowListRequests += 1;
      try {
        if (slowList) await new Promise(resolve => setTimeout(resolve, 600));
        const response = await route.fetch();
        await route.fulfill({ response });
      } finally {
        inFlight -= 1;
      }
    });

    await page.goto(`${app.origin}/__byok-api__/#/calls`);
    await expect(page.getByText("暂无调用记录", { exact: true })).toBeVisible();
    await page.waitForTimeout(250);

    // Emit calls every 230ms while each /api/llm-calls fetch takes 600ms.
    slowList = true;
    let renderedMidBurst = false;
    for (let index = 1; index <= 8; index += 1) {
      const response = await app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/burst-${index}`);
      expect(response.ok(), await response.text()).toBeTruthy();
      if (index < 8 && await page.getByText("成功", { exact: true }).first().isVisible()) {
        renderedMidBurst = true;
      }
      await page.waitForTimeout(230);
    }

    expect(renderedMidBurst).toBe(true);
    expect(maxInFlight).toBe(1);
    await expect(page.getByRole("row")).toHaveCount(9, { timeout: 5_000 });
    expect(slowListRequests).toBeLessThanOrEqual(3);
  } finally {
    await page.unrouteAll({ behavior: "ignoreErrors" });
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test("calls page reconciles external DB changes without SSE events while visible and stops when inactive", async ({ page, app }) => {
  await page.clock.install();
  let externalCallVisible = false;
  let listRequests = 0;
  const externalCall = {
    source: "external_api",
    call_id: "external-instance-call-1",
    run_id: "run-ext-1",
    conversation_id: "conv-ext-1",
    model_hash: app.model.model_hash,
    provider_type: "openai",
    provider_url: "http://127.0.0.1:1/v1/responses",
    request_type: "responses",
    request_url: "/v1/responses",
    model_id: "gpt-test",
    display_name: "Cross-instance model",
    reasoning_effort: null,
    fast: false,
    status: "completed",
    finish_reason: "stop",
    created_at_ms: Date.now(),
    ttfb_ms: 80,
    ttft_ms: 100,
    ttfr_ms: 90,
    duration_ms: 200,
    input_tokens: 10,
    output_tokens: 5,
    total_tokens: 15,
    cache_read_tokens: 0,
    cache_write_tokens: 0,
    reasoning_tokens: 0,
    message_count: 1,
    tool_count: 0,
    http_status: 200,
    error_kind: null,
    error_message: null,
    detailed: false,
  };

  const sseConnected = Promise.withResolvers();
  page.on("response", response => {
    if (new URL(response.url()).pathname === "/__byok-api__/api/llm-calls/events" && response.status() === 200) {
      sseConnected.resolve();
    }
  });
  await page.route(/\/__byok-api__\/api\/llm-calls\?limit=200$/, async route => {
    listRequests += 1;
    await route.fulfill({ status: 200, json: externalCallVisible ? [externalCall] : [] });
  });

  await page.goto(`${app.origin}/__byok-api__/#/calls`);
  await expect(page.getByText("暂无调用记录", { exact: true })).toBeVisible();
  await sseConnected.promise;
  // Wait for both initial mount and post-open handshake refreshes to complete before mutating DB.
  await expect.poll(() => listRequests).toBeGreaterThanOrEqual(2);
  const requestsBeforeExternalWrite = listRequests;

  // Another server instance writes a call to shared SQLite without emitting on this SSE stream.
  externalCallVisible = true;
  await page.clock.fastForward(10_500);
  await expect(page.getByText("Cross-instance model", { exact: true })).toBeVisible();
  expect(listRequests).toBeGreaterThan(requestsBeforeExternalWrite);

  // Switching away via KeepAlive must stop reconciliation completely.
  await page.getByRole("link", { name: "模型", exact: true }).click();
  await expect(page.getByRole("heading", { name: "模型", exact: true })).toBeVisible();
  const requestsAfterLeave = listRequests;
  await page.clock.fastForward(25_000);
  expect(listRequests).toBe(requestsAfterLeave);
});

test("home page still shows quick start when first filtered overview fails", async ({ page, app }) => {
  let takeoverEnabled = false;
  let failUnfiltered = false;
  let unfilteredRequests = 0;

  await page.route("**/api/harness/cursor/status", route => route.fulfill({
    json: { ca: "ready", integration: takeoverEnabled ? "enabled" : "disabled", settings_applied: takeoverEnabled },
  }));
  await page.route(/\/__byok-api__\/api\/overview(\?.*)?$/, async route => {
    const url = new URL(route.request().url());
    if (url.searchParams.has("start_ms") && !url.searchParams.has("bucket_ms")) {
      await route.fulfill({ status: 503, json: { message: "Filtered overview unavailable" } });
      return;
    }
    if (!url.search) {
      unfilteredRequests += 1;
      if (failUnfiltered) {
        await route.fulfill({ status: 503, json: { message: "Unfiltered overview unavailable" } });
        return;
      }
    }
    const response = await route.fetch();
    await route.fulfill({ response });
  });

  // Case 1: setup incomplete (takeover off) + first filtered overview fails -> unfiltered fallback runs and shows quick start.
  await page.goto(`${app.origin}/__byok-api__/#/`);
  await expect.poll(() => unfilteredRequests).toBeGreaterThanOrEqual(1);
  await expect(page.getByText("快速开始", { exact: true })).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();

  // Case 2: models + takeover ready, first filtered overview fails -> falls back to unfiltered overview and renders quick start.
  takeoverEnabled = true;
  unfilteredRequests = 0;
  await page.reload();
  await expect.poll(() => unfilteredRequests).toBeGreaterThanOrEqual(1);
  await expect(page.getByText("快速开始", { exact: true })).toBeVisible();
  await expect(page.getByText("建议验证", { exact: true })).toBeVisible();

  // Case 3: both filtered and unfiltered overview fail -> never fabricate onboarding state.
  failUnfiltered = true;
  unfilteredRequests = 0;
  await page.reload();
  await expect.poll(() => unfilteredRequests).toBeGreaterThanOrEqual(1);
  await expect(page.getByText("Unfiltered overview unavailable", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("快速开始", { exact: true })).toHaveCount(0);
});

test("calls page throttles busy SSE auto-refreshes to 2 seconds while keeping manual refresh immediate", async ({ page, app }) => {
  await page.clock.install();
  const upstream = createServer((request, response) => {
    request.resume();
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.end([
      { type: "response.output_text.delta", delta: "ok" },
      { type: "response.completed", response: { status: "completed", output: [] } },
    ].map(event => `data: ${JSON.stringify(event)}\n\n`).join(""));
  });
  await new Promise(resolve => upstream.listen(0, "127.0.0.1", resolve));

  try {
    const updated = await app.api.put(`/__byok-api__/api/models/${app.model.model_hash}`, {
      data: { ...app.model, base_url: `http://127.0.0.1:${upstream.address().port}/v1` },
    });
    expect(updated.ok(), await updated.text()).toBeTruthy();
    const updatedModel = await updated.json();

    let listRequests = 0;
    const sseConnected = Promise.withResolvers();
    page.on("response", response => {
      const url = new URL(response.url());
      if (url.pathname === "/__byok-api__/api/llm-calls" && response.status() === 200) {
        listRequests += 1;
      }
      if (url.pathname === "/__byok-api__/api/llm-calls/events" && response.status() === 200) {
        sseConnected.resolve();
      }
    });

    await page.goto(`${app.origin}/__byok-api__/#/calls`);
    await expect(page.getByText("暂无调用记录", { exact: true })).toBeVisible();
    await sseConnected.promise;
    await expect.poll(() => listRequests).toBeGreaterThanOrEqual(2);
    const baselineRequests = listRequests;

    // Emit 20 calls spread across 10 virtual seconds (every 500ms); auto-refreshes must stay throttled (~1 per 2s).
    for (let index = 1; index <= 20; index += 1) {
      const res = await app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/throttle-${index}`);
      expect(res.ok(), await res.text()).toBeTruthy();
      await new Promise(resolve => setTimeout(resolve, 25));
      await page.clock.fastForward(500);
    }
    // Flush trailing refresh after the last event.
    await page.clock.fastForward(2_500);
    await expect.poll(async () => (await (await app.api.get("/__byok-api__/api/llm-calls?limit=200")).json()).length).toBe(20);
    const throttledRequests = listRequests - baselineRequests;
    expect(throttledRequests).toBeGreaterThanOrEqual(4);
    expect(throttledRequests).toBeLessThanOrEqual(7);
    await expect(page.getByText("成功", { exact: true }).first()).toBeVisible();

    // Clicking manual Refresh inside the 2-second throttle window must fire immediately.
    const extraRes = await app.api.post(`/__byok-api__/api/models/${updatedModel.model_hash}/test/throttle-manual`);
    expect(extraRes.ok(), await extraRes.text()).toBeTruthy();
    await new Promise(resolve => setTimeout(resolve, 25));
    const beforeManual = listRequests;
    await page.getByRole("button", { name: "刷新", exact: true }).click();
    await expect.poll(() => listRequests).toBe(beforeManual + 1);
  } finally {
    upstream.closeAllConnections();
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});
