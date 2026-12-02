import { api } from "../../shared/api";
import { createStore } from "../../shared/store/createStore";
import type { LlmCall } from "../../shared/api";
type CallsState = {
  calls: LlmCall[];
  loaded: boolean;
  error: string | null;
};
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

async function runRefreshLoop(): Promise<void> {
  try {
    do {
      pendingRefresh = false;
      try {
        const calls = await api.calls();
        update({
          calls,
          loaded: true,
          error: null
        });
      } catch (cause) {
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
  refreshCalls(): Promise<void> {
    if (activeRefresh) {
      pendingRefresh = true;
      return activeRefresh;
    }
    activeRefresh = runRefreshLoop();
    return activeRefresh;
  },
  async openCallDetails(callId: string) {
    await perform(() => api.openCallDetails(callId));
  }
};
export const useCallsStore = state.useSnapshot;
