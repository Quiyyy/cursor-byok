import { useEffect, useId, useRef, useState } from "react";
import { useKeepAliveContext } from "keepalive-for-react";
import { api, type CursorServiceStatus, type CursorServiceSync } from "../../shared/api";
import { Button } from "../../shared/ui/Button";
import { Card } from "../../shared/ui/Card";
import { Icon } from "../../shared/ui/Icon";
import { checkIcon, chevronDownIcon, codeIcon, informationOutlineIcon, loaderIcon, modelsIcon, refreshLineIcon } from "../../shared/ui/icons";
import controls from "../../shared/ui/Controls.module.scss";
import { useMessage } from "../../shared/ui/message";
import { TooltipTrigger } from "../../shared/ui/TooltipTrigger";
import { PageContent } from "../../shell/layout/PageContent";
import { PageActions } from "../../shell/PageActions";
import archIconUrl from "../../../src-tauri/icons/icon-small.svg?no-inline";
import { cursorStore, useCursorStore } from "./state";
import styles from "./CursorServicePage.module.scss";

type Action = "open" | "copy" | Parameters<typeof api.configureCursorService>[0];
type Activation = NonNullable<CursorServiceStatus["activation"]>["state"];

function isSwitching(state?: Activation) {
  return state === "waiting" || state === "switching";
}

function actionError(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function activationLabel(state: Activation) {
  switch (state) {
    case "waiting": return t("当前请求结束后自动切换");
    case "switching": return t("正在切换适配…");
    case "active": return t("新适配已生效");
    case "saved": return t("已保存，下次开启接管时生效");
    case "rolledBack": return t("切换失败，已回到原版本");
    case "failed": return t("适配未生效");
  }
}

function SyncFeedback({ updated, conflicts }: CursorServiceSync) {
  return <div role="status" className={styles.syncResult}>
    {updated.length > 0 && <p>{t("已将 {count} 个文件同步到草稿，应用后生效。", { count: updated.length })}</p>}
    {!updated.length && !conflicts.length && <p>{t("没有可同步的默认更新。")}</p>}
    {conflicts.length > 0 && <>
      <p>{t("已保留本地修改。请手动合并以下文件。")}</p>
      <ul>{conflicts.map(name => <li key={name}><code dir="auto">{name}</code></li>)}</ul>
    </>}
  </div>;
}

export function CursorServicePage() {
  const { active } = useKeepAliveContext();
  const { cursorHarness, operation, error: harnessError } = useCursorStore();
  const [status, setStatus] = useState<CursorServiceStatus | null>(null);
  const [statusError, setStatusError] = useState("");
  const [pending, setPending] = useState<Action | null>(null);
  const [error, setError] = useState("");
  const [checked, setChecked] = useState<string | null>(null);
  const [sync, setSync] = useState<CursorServiceSync | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [retry, setRetry] = useState(0);
  const lastStatus = useRef<CursorServiceStatus | null>(null);
  const trustNotice = useId();
  const manual = useId();
  const message = useMessage();

  // Agent commands run outside this window. Re-read on focus, and only poll
  // while this page is visible. A switch needs quicker updates than idle use.
  useEffect(() => {
    if (!active || pending) return;
    let disposed = false;
    let reading = false;
    let timer: number | undefined;
    async function refresh() {
      window.clearTimeout(timer);
      if (disposed || reading || document.hidden) return;
      reading = true;
      try {
        const next = await api.cursorService();
        if (disposed) return;
        const previous = lastStatus.current;
        lastStatus.current = next;
        setStatus(next);
        setStatusError("");
        const changed = previous && (previous.customized !== next.customized ||
          previous.activation?.id !== next.activation?.id || previous.activation?.state !== next.activation?.state);
        if (changed) {
          setChecked(null);
          setSync(null);
          // A failed restore can clear the activation while the snapshot is still unreadable.
          if (!next.selectionError || !previous.selectionError) setError("");
        }
        const harness = cursorStore.getSnapshot();
        if (!isSwitching(next.activation?.state) && !harness.operation && !harness.busy &&
          (changed || (harness.cursorHarness?.service_pid ?? null) !== next.pid)) {
          void cursorStore.refresh();
        }
      } catch (cause) {
        if (disposed) return;
        setStatus(null);
        setStatusError(actionError(cause));
      } finally {
        reading = false;
        if (!disposed && !document.hidden) {
          timer = window.setTimeout(refresh, isSwitching(lastStatus.current?.activation?.state) ? 800 : 4000);
        }
      }
    }
    void refresh();
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener("focus", refresh);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener("focus", refresh);
    };
  }, [active, pending, retry, cursorHarness?.integration, cursorHarness?.service_pid]);

  async function run(action: Action) {
    setPending(action);
    setChecked(null);
    setError("");
    try {
      if (action === "open") {
        await api.openCursorService();
      } else if (action === "copy") {
        const path = await api.prepareCursorServiceWorkspace();
        const endpoint = window.location.origin + "/__byok-api__/api/harness/cursor/service";
        await api.copyCursorText(t('在 {path} 按 AGENTS.md 修复 Cursor 适配，保留我的修改。driver/ 以当前用户权限执行，先审阅代码。直接运行 node byok.cjs activate，核实结果并复测。勿手动开关接管，重启 Cursor 前先问我。无 Node 时向 {endpoint} POST JSON 字符串 "activate"，用 GET 查询结果。', { path, endpoint }));
        message(t("已复制指令，可以粘贴给你的 Agent。"));
      } else if (action === "sync") {
        setSync(null);
        setSync(await api.configureCursorService("sync"));
      } else if (action === "check") {
        const response = await api.configureCursorService("check");
        setChecked(response.cursor?.version ?? "");
      } else {
        const response = await api.configureCursorService(action);
        lastStatus.current = response;
        setStatus(response);
        setStatusError("");
        setSync(null);
        if (action === "restore") message(t("接管已停止并还原。"));
        if (!isSwitching(response.activation?.state)) await cursorStore.refresh();
      }
    } catch (cause) {
      setError(actionError(cause));
    } finally {
      setPending(null);
    }
  }

  // A manual preflight describes the current draft. The last failed activation
  // belongs to an older attempt and must not obscure a successful retry.
  const activation = checked === null && pending !== "activate" ? status?.activation : undefined;
  const switching = isSwitching(activation?.state);
  const failed = activation?.state === "rolledBack" || activation?.state === "failed";
  const busy = pending !== null || switching || Boolean(operation);
  const needsRecovery = !switching && Boolean(status?.recoveryPending || cursorHarness?.integration === "degraded");
  const customized = status?.customized;
  const unavailable = status?.selectionError || statusError || (!cursorHarness && harnessError);
  const headline = unavailable ? t("无法读取接管状态")
    : !status || !cursorHarness ? t("正在读取服务状态…")
    : pending === "activate" ? t("正在验证并应用…")
    : failed && activation ? activationLabel(activation.state)
    : needsRecovery ? t("请先完成上次接管的还原。")
    : checked !== null ? (checked ? t("Cursor {version} 适配预检通过。", { version: checked }) : t("原生接管服务预检通过"))
    : activation ? activationLabel(activation.state)
    : status.pendingActivation ? activationLabel("saved")
    : cursorHarness.integration === "enabled" ? t("接管已就绪") : t("接管已关闭");
  const issue = error || unavailable || (failed && activation?.message);
  const working = switching || pending === "activate" || (!unavailable && (!status || !cursorHarness));
  const attention = Boolean(issue || needsRecovery || failed);
  const canApply = status && cursorHarness && !unavailable && !needsRecovery && !busy;

  return <>
    <PageActions>
      <Button variant="ghost" aria-expanded={expanded} aria-controls={manual} onClick={() => setExpanded(!expanded)}>
        {t("更多操作")}<Icon icon={chevronDownIcon} className={expanded ? styles.up : undefined} />
      </Button>
    </PageActions>
    <PageContent title={t("适配")} sections={[{
      key: "cursor", estimatedHeight: 290,
      content: <div className={styles.content} data-expanded={expanded}>
        <div className={styles.overview}>
          <div className={styles.pair} aria-hidden="true">
            <div className={styles.tile}><Icon icon={modelsIcon} size="2em" /></div>
            <div className={styles.bridge} data-issue={attention} data-ready={!working && cursorHarness?.integration === "enabled"}>
              <Icon icon={working ? loaderIcon : attention ? informationOutlineIcon : cursorHarness?.integration === "enabled" ? checkIcon : codeIcon}
                size="1.35em" className={working ? controls.spin : undefined} />
            </div>
            <div className={styles.tile}><svg viewBox="0 0 64 64"><use href={`${archIconUrl}#arch`} /></svg></div>
          </div>
          <h2 role="status">{headline}</h2>
          {status && customized !== null && <div className={styles.meta}>
            <span>{customized ? t("本地适配") : t("默认适配")}</span>
            {status.managedDriver && <span>{t("兼容驱动 {version}", { version: status.managedDriver.version })}</span>}
          </div>}
          {issue && <p className={styles.error} role="alert">{issue}</p>}
          {activation?.state === "active" && !unavailable && !needsRecovery &&
            <p>{t("如果修改了原生驱动，可能还需要重启 Cursor。")}</p>}
          <div className={styles.buttons}>
            <Button variant="primary" disabled={busy} onClick={() => void run("copy")}>{t("复制 Agent 指令")}</Button>
            <Button disabled={busy} onClick={() => void run("open")}>{t("打开服务源码")}</Button>
            {needsRecovery && <Button disabled={busy} onClick={() => void run("restore")}>{t("停止并恢复")}</Button>}
            {unavailable && <Button disabled={busy} onClick={() => { setError(""); setRetry(retry + 1); void cursorStore.refresh(); }}>{t("重试")}</Button>}
          </div>
        </div>
        {expanded && <Card className={styles.manual} id={manual}>
          {status?.hasWorkspace
            ? <div className={styles.path}><span>{t("工作目录")}</span><code dir="auto">{status.workspace}</code></div>
            : <p>{t("打开服务源码或复制 Agent 指令后，即可验证和应用修改。")}</p>}
          <div className={styles.buttons}>
            <Button aria-describedby={trustNotice} disabled={!canApply || !status?.hasWorkspace} onClick={() => void run("activate")}>
              {pending === "activate" ? t("正在应用…") : t("应用修改")}
            </Button>
            <Button variant="ghost" aria-describedby={trustNotice} disabled={busy || !status?.hasWorkspace} onClick={() => void run("check")}>
              {pending === "check" ? t("正在验证…") : t("仅验证")}
            </Button>
            {status?.hasWorkspace && <TooltipTrigger label={t("将随 BYOK 发布的默认更新合并到草稿，保留你的修改。")}>
              <Button variant="ghost" disabled={busy} onClick={() => void run("sync")}>
                <Icon icon={refreshLineIcon} />{pending === "sync" ? t("正在同步…") : t("同步默认更新")}
              </Button>
            </TooltipTrigger>}
            {(customized || status?.selectionError) && <TooltipTrigger label={t("恢复 BYOK 随附的默认适配，保留工作目录中的源码。")}>
              <Button variant="ghost" disabled={!canApply} onClick={() => void run("builtin")}>{t("恢复默认")}</Button>
            </TooltipTrigger>}
          </div>
          <p id={trustNotice}>{t("验证和应用会以当前用户权限运行 driver/ 下的代码。请只运行可信源码。")}</p>
          {sync && <SyncFeedback {...sync} />}
        </Card>}
      </div>,
    }]} />
  </>;
}
