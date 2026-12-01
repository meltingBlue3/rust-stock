import { invoke } from "@tauri-apps/api/core";
import { useEffect, useMemo, useState } from "react";
import { createEmptyQuotesStore, markQuotesRefreshError, mergeQuoteBatch } from "../../quotes.ts";
import { effectivePrice } from "../../trading.ts";
import type { Quote } from "../../types.ts";

export function useLiveQuotes(inputs: string[], enabled: boolean, refresh: number, poll = true) {
  const fingerprint = [...new Set(inputs)].sort().join("|");
  const [store, setStore] = useState(createEmptyQuotesStore);
  useEffect(() => {
    if (!enabled || !fingerprint) return;
    const keys = fingerprint.split("|");
    let disposed = false;
    let busy = false;
    const run = async () => {
      if (busy) return;
      busy = true;
      const started = Date.now();
      try {
        const batch = await invoke<Quote[]>("quote_batch", { inputs: keys });
        if (disposed) return;
        const time = new Date().toLocaleTimeString("zh-CN");
        const priced = batch.filter((quote) => effectivePrice(quote) !== null);
        setStore((previous) => mergeQuoteBatch(previous, priced, time, poll, keys, started));
      } catch (error) {
        if (!disposed) setStore((previous) => markQuotesRefreshError(previous, String(error), keys, started));
      } finally { busy = false; }
    };
    void run();
    const timer = poll ? window.setInterval(() => void run(), 10_000) : undefined;
    return () => { disposed = true; window.clearInterval(timer); };
  }, [fingerprint, enabled, refresh, poll]);
  const quotes = useMemo(() => Object.fromEntries(Object.entries(store.byKey).map(([key, entry]) => [key, entry.quote])), [store.byKey]);
  const stale = new Set(fingerprint.split("|").filter((key) => store.byKey[key]?.staleError || (store.lastRefreshError && !store.byKey[key])));
  return { quotes, stale, refreshed: fingerprint ? store.lastRefreshAt : null, error: fingerprint ? store.lastRefreshError : null };
}
