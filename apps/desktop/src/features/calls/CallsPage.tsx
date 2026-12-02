import { useEffect, useState } from "react";
import { useKeepAliveContext } from "keepalive-for-react";
import { api } from "../../shared/api";
import { CallTable } from "./CallTable";
import { PageContent } from "../../shell/layout/PageContent";
import { callsStore, useCallsStore } from "./state";
import styles from "./CallsPage.module.scss";
import { PageActions } from "../../shell/PageActions";
import { TextInput } from "../../shared/ui/FormControls";
import { Select } from "../../shared/ui/Select";
import { TextTabs } from "../../shared/ui/TextTabs";
import { Icon } from "../../shared/ui/Icon";
import { refreshLineIcon, searchIcon } from "../../shared/ui/icons";
import controls from "../../shared/ui/Controls.module.scss";
import { CallDetailDialog } from "./CallDetailDialog";

const SSE_REFRESH_DEBOUNCE_MS = 200;
const FALLBACK_IDLE_POLL_MS = 15_000;
const FALLBACK_RUNNING_POLL_MS = 3_000;

export function CallsPage() {
  const keepAlive = useKeepAliveContext();
  const isPageActive = keepAlive._cacheKey ? keepAlive.active : true;
  const { calls, loaded, error } = useCallsStore();
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState("all");
  const [showFilters, setShowFilters] = useState(false);
  const [source, setSource] = useState("all");
  const [selectedCall, setSelectedCall] = useState<string | null>(null);
  const filtered = calls.filter((call) => (status === "all" || call.status === status)
    && (source === "all" || call.source === source)
    && `${call.display_name} ${call.model_id} ${call.error_message ?? ""} ${call.call_id}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));

  useEffect(() => {
    if (!isPageActive) return;

    let disposed = false;
    let eventSource: EventSource | null = null;
    let debounceTimer: number | null = null;
    let fallbackTimer: number | null = null;
    let fallbackPollInFlight = false;
    let sseDisconnected = false;

    const clearDebounceTimer = () => {
      if (debounceTimer !== null) {
        window.clearTimeout(debounceTimer);
        debounceTimer = null;
      }
    };

    const clearFallbackTimer = () => {
      if (fallbackTimer !== null) {
        window.clearTimeout(fallbackTimer);
        fallbackTimer = null;
      }
    };

    const closeEventSource = () => {
      if (eventSource) {
        eventSource.close();
        eventSource = null;
      }
    };

    const refreshCalls = () => {
      if (!disposed && document.visibilityState === "visible") {
        void callsStore.refreshCalls();
      }
    };

    const scheduleDebouncedRefresh = () => {
      if (disposed || document.visibilityState !== "visible" || debounceTimer !== null) return;
      debounceTimer = window.setTimeout(() => {
        debounceTimer = null;
        refreshCalls();
      }, SSE_REFRESH_DEBOUNCE_MS);
    };

    const scheduleFallbackPoll = () => {
      if (disposed || !sseDisconnected || document.visibilityState !== "visible" || fallbackTimer !== null || fallbackPollInFlight) return;
      const delay = callsStore.getSnapshot().calls.some((call) => call.status === "running")
        ? FALLBACK_RUNNING_POLL_MS
        : FALLBACK_IDLE_POLL_MS;
      fallbackTimer = window.setTimeout(() => {
        fallbackTimer = null;
        if (disposed || !sseDisconnected || document.visibilityState !== "visible") return;
        fallbackPollInFlight = true;
        void callsStore.refreshCalls().finally(() => {
          fallbackPollInFlight = false;
          scheduleFallbackPoll();
        });
      }, delay);
    };

    const connectEvents = () => {
      if (disposed || document.visibilityState !== "visible") return;
      if (typeof EventSource !== "function") {
        sseDisconnected = true;
        scheduleFallbackPoll();
        return;
      }
      if (eventSource && eventSource.readyState !== EventSource.CLOSED) return;
      closeEventSource();
      const next = new EventSource(api.callsEventsUrl());
      eventSource = next;
      next.addEventListener("open", () => {
        if (disposed || eventSource !== next) return;
        const wasDisconnected = sseDisconnected;
        sseDisconnected = false;
        clearFallbackTimer();
        if (wasDisconnected) refreshCalls();
      });
      next.addEventListener("calls", () => {
        if (disposed || eventSource !== next) return;
        scheduleDebouncedRefresh();
      });
      next.addEventListener("error", () => {
        if (disposed || eventSource !== next) return;
        sseDisconnected = true;
        if (next.readyState === EventSource.CLOSED) {
          closeEventSource();
        }
        scheduleFallbackPoll();
      });
    };

    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        connectEvents();
        refreshCalls();
      } else {
        clearDebounceTimer();
        clearFallbackTimer();
        closeEventSource();
      }
    };

    const handleFocus = () => {
      if (document.visibilityState === "visible") {
        connectEvents();
        refreshCalls();
      }
    };

    if (document.visibilityState === "visible") {
      connectEvents();
      refreshCalls();
    }
    window.addEventListener("focus", handleFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      disposed = true;
      clearDebounceTimer();
      clearFallbackTimer();
      closeEventSource();
      window.removeEventListener("focus", handleFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [isPageActive]);

  const emptyText = !loaded && !error
    ? t("正在加载调用记录…")
    : calls.length === 0 && error
      ? error
      : calls.length === 0
        ? t("暂无调用记录")
        : t("没有匹配的调用记录");

  const content = <div className={styles.page}>
    <CallTable key={`${query}:${status}:${source}`} calls={filtered} emptyText={emptyText} onDetails={(call) => setSelectedCall(call.call_id)} />
  </div>;
  return <>
    <PageActions>
      <TextTabs ariaLabel={t("调用筛选")} options={[{ value: "all", label: t("全部") }, { value: "failed", label: t("失败") }]} value={status} onChange={setStatus} />
      <button className={controls.iconButton} type="button" aria-label={t("筛选")} aria-expanded={showFilters} onClick={() => setShowFilters(!showFilters)}><Icon icon={searchIcon} /></button>
      <button className={controls.iconButton} type="button" aria-label={t("刷新")} onClick={() => void callsStore.refreshCalls()}><Icon icon={refreshLineIcon} /></button>
    </PageActions>
    {showFilters && <PageActions position="filters"><div className={styles.filters}>
      <TextInput value={query} onChange={(event) => setQuery(event.target.value)} aria-label={t("搜索模型、错误或调用 ID")} placeholder={t("搜索模型、错误或调用 ID")} />
      <Select value={source} onChange={setSource} ariaLabel={t("调用来源")} options={[
        { value: "all", label: t("全部来源") },
        { value: "native_agent", label: "Cursor Agent" },
        { value: "commit", label: "Commit" },
        { value: "external_api", label: "External API" },
        { value: "model_test", label: t("模型测试") },
      ]} />
      <Select value={status} onChange={setStatus} ariaLabel={t("调用状态")} options={[
        { value: "all", label: t("全部状态") }, { value: "failed", label: t("失败") },
        { value: "completed", label: t("成功") }, { value: "running", label: t("进行中") }, { value: "cancelled", label: t("已取消") },
      ]} />
    </div></PageActions>}
    <PageContent fixed title={t("调用")} contentClassName={styles.pageContent} sections={[{ key: "calls", estimatedHeight: 720, content }]} />
    <CallDetailDialog callId={selectedCall} onClose={() => setSelectedCall(null)} />
  </>;
}
