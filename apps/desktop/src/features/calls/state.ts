import { api } from "../../shared/api";
import { createStore } from "../../shared/store/createStore";
import type { LlmCall } from "../../shared/api";

const DEFAULT_REFRESH_TIMEOUT_MS = 10_000;

type CallsState = {
  calls: LlmCall[];
  loaded: boolean;
  error: string | null;
};

type RefreshCallsOptions = {
  timeoutMs?: number;
};

class RefreshTimeoutError extends Error {
  constructor(cause?: unknown) {
    super(t("刷新调用记录超时"), cause !== undefined ? { cause } : undefined);
  }
}

const state = createStore<CallsState>({
  calls: [],
  loaded: false,
  error: null
});
const update = state.update;
let activeRefresh: Promise<void> | null = null;
let pendingRefresh = false;

async function perform(task: () => Promise<void>) {
  update({
    error: null
  });
  try {
    await task();
  } catch (cause) {
    update({
      error: cause instanceof Error ? cause.message : String(cause)
    });
  }
}

async function fetchCallsWithTimeout(timeoutMs: number): Promise<LlmCall[]> {
  const controller = new AbortController();
  let timer: ReturnType<typeof window.setTimeout> | null = null;
  let timedOut = false;
  const requestPromise = api.calls(controller.signal);
  // Avoid unhandled rejections if the timeout wins the race before fetch aborts.
  void requestPromise.catch(() => undefined);
  const timeoutPromise = new Promise<never>((_resolve, reject) => {
    timer = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
      reject(new RefreshTimeoutError());
    }, timeoutMs);
  });
  try {
    return await Promise.race([requestPromise, timeoutPromise]);
  } catch (cause) {
    if (timedOut) {
      throw cause instanceof RefreshTimeoutError ? cause : new RefreshTimeoutError(cause);
    }
    throw cause;
  } finally {
    if (timer !== null) window.clearTimeout(timer);
  }
}

async function runRefreshLoop(timeoutMs: number): Promise<void> {
  try {
    do {
      pendingRefresh = false;
      try {
        const calls = await fetchCallsWithTimeout(timeoutMs);
        update({
          calls,
          loaded: true,
          error: null
        });
      } catch (cause) {
        if (cause instanceof RefreshTimeoutError) {
          // Do not hot-loop immediately after a timeout; release the single-flight lock
          // while preserving previously loaded calls until the next trigger retries.
          pendingRefresh = false;
        }
        update({
          loaded: true,
          error: cause instanceof Error ? cause.message : String(cause)
        });
      }
    } while (pendingRefresh);
  } finally {
    activeRefresh = null;
  }
}

export const callsStore = {
  getSnapshot: state.getSnapshot,
  refreshCalls(options?: RefreshCallsOptions): Promise<void> {
    if (activeRefresh) {
      pendingRefresh = true;
      return activeRefresh;
    }
    const timeoutMs = options?.timeoutMs ?? DEFAULT_REFRESH_TIMEOUT_MS;
    activeRefresh = runRefreshLoop(timeoutMs);
    return activeRefresh;
  },
  async openCallDetails(callId: string) {
    await perform(() => api.openCallDetails(callId));
  }
};
export const useCallsStore = state.useSnapshot;
