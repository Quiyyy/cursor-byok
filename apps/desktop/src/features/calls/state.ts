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
let latestRefreshSeq = 0;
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
export const callsStore = {
  getSnapshot: state.getSnapshot,
  async refreshCalls() {
    const seq = ++latestRefreshSeq;
    try {
      const calls = await api.calls();
      if (seq !== latestRefreshSeq) return;
      update({
        calls,
        loaded: true,
        error: null
      });
    } catch (cause) {
      if (seq !== latestRefreshSeq) return;
      update({
        loaded: true,
        error: cause instanceof Error ? cause.message : String(cause)
      });
    }
  },
  async openCallDetails(callId: string) {
    await perform(() => api.openCallDetails(callId));
  }
};
export const useCallsStore = state.useSnapshot;
