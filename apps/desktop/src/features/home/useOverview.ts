import { useEffect, useState } from "react";
import { api, type Overview } from "../../shared/api";
import { createStore } from "../../shared/store/createStore";
import { message } from "../../shared/ui/message";
const invalidation = createStore({
  revision: 0,
  error: null as string | null
});
export const invalidateOverview = () => invalidation.update({
  revision: invalidation.getSnapshot().revision + 1
});
export const useOverviewRevision = () => invalidation.useSnapshot().revision;
const empty: Overview = {
  metrics: {
    llm_calls: 0,
    successful_calls: 0,
    failed_calls: 0,
    token_usage: 0,
    prompt_tokens: 0,
    input_tokens: 0,
    cache_read_tokens: 0,
    cache_write_tokens: 0,
    output_tokens: 0
  },
  token_usage_granularity: "day",
  token_usage_series: []
};
export function useOverview(range: {
  startMs: number;
  endMs: number;
} | null, modelHashes: string[] | undefined, refreshVersion: number, enabled = true) {
  const {
    revision
  } = invalidation.useSnapshot();
  const epoch = `${refreshVersion}:${revision}`;
  const [state, setState] = useState<{ overview: Overview; epoch: string } | null>(null);
  const [settledEpoch, setSettledEpoch] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const startMs = range?.startMs,
    endMs = range?.endMs;
  useEffect(() => {
    if (!enabled) {
      setBusy(false);
      return;
    }
    let active = true;
    setBusy(true);
    // A null range requests all persisted calls, independently of chart filters.
    void api.overview(startMs == null || endMs == null ? undefined : {
      startMs,
      endMs,
      modelHashes
    }).then(next => {
      if (active) setState({ overview: next, epoch });
    }).catch(cause => {
      if (active) message(cause instanceof Error ? cause.message : String(cause));
    }).finally(() => {
      if (active) {
        setSettledEpoch(epoch);
        setBusy(false);
      }
    });
    return () => {
      active = false;
    };
  }, [startMs, endMs, modelHashes, refreshVersion, revision, enabled, epoch]);
  return {
    overview: state?.overview ?? empty,
    loaded: state !== null,
    currentEpochLoaded: state?.epoch === epoch,
    currentEpochSettled: settledEpoch === epoch,
    busy
  };
}
