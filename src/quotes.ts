import type { AlertRuleType, Instrument, Quote } from "./types.ts";

export type QuoteEntry = {
  quote: Quote;
  updatedAt: string;
  refreshStartedAt: number;
  staleError: string | null;
};

export type QuotesStore = {
  byKey: Record<string, QuoteEntry>;
  batchSeq: number;
  lastBatchStartedAt: number;
  lastRefreshAt: string | null;
  lastRefreshError: string | null;
  tradingSession: boolean;
};

export function instrumentKey(
  item: Pick<Instrument, "market" | "kind" | "symbol">,
): string {
  return `${item.market.toUpperCase()}:${item.kind}:${item.symbol}`;
}

export function instrumentDisplayCode(
  item: Pick<Instrument, "market" | "symbol">,
): string {
  return `${item.symbol}.${item.market.toUpperCase()}`;
}

export function createEmptyQuotesStore(): QuotesStore {
  return {
    byKey: {},
    batchSeq: 0,
    lastBatchStartedAt: 0,
    lastRefreshAt: null,
    lastRefreshError: null,
    tradingSession: false,
  };
}

/**
 * Returns `true` when `incoming` is at least as fresh as `existing`
 * based on `(tradingDate, time)`. Prevents delayed responses from
 * overwriting newer ticks with older timestamps.
 */
export function isQuoteNotOlder(
  incoming: Pick<Quote, "tradingDate" | "time">,
  existing: Pick<Quote, "tradingDate" | "time">,
): boolean {
  const dateCmp = incoming.tradingDate.localeCompare(existing.tradingDate);
  if (dateCmp !== 0) {
    return dateCmp > 0;
  }
  return incoming.time.localeCompare(existing.time) >= 0;
}

export function mergeQuoteSingle(
  store: QuotesStore,
  quote: Quote,
  updatedAt: string,
  startedAt: number,
): QuotesStore {
  const key = instrumentKey(quote);
  const existing = store.byKey[key];
  if (
    existing &&
    (startedAt < existing.refreshStartedAt ||
      !isQuoteNotOlder(quote, existing.quote))
  ) {
    return store;
  }
  return {
    ...store,
    byKey: {
      ...store.byKey,
      [key]: {
        quote,
        updatedAt,
        refreshStartedAt: startedAt,
        staleError: null,
      },
    },
  };
}

export function mergeQuoteBatch(
  store: QuotesStore,
  quotes: readonly Quote[],
  fetchedAt: string,
  tradingSession: boolean,
  requestedKeys: readonly string[],
  startedAt: number,
  partialError?: string | null,
): QuotesStore {
  const nextByKey: Record<string, QuoteEntry> = { ...store.byKey };
  const returnedKeys = new Set<string>();
  let acceptedCount = 0;
  let staleQuoteError: string | null = null;

  for (const quote of quotes) {
    const key = instrumentKey(quote);
    returnedKeys.add(key);
    const existing = nextByKey[key];
    if (existing) {
      if (startedAt < existing.refreshStartedAt) continue;
      if (!isQuoteNotOlder(quote, existing.quote)) {
        staleQuoteError ??= existing.staleError;
        continue;
      }
    }
    nextByKey[key] = {
      quote,
      updatedAt: fetchedAt,
      refreshStartedAt: startedAt,
      staleError: null,
    };
    acceptedCount += 1;
  }

  let missingCount = 0;
  const missingReason = partialError?.trim() || "本轮批量刷新未返回最新报价";
  for (const key of requestedKeys) {
    const existing = nextByKey[key];
    if (
      returnedKeys.has(key) ||
      (existing && startedAt < existing.refreshStartedAt)
    ) {
      continue;
    }
    missingCount += 1;
    if (existing) {
      nextByKey[key] = {
        ...existing,
        refreshStartedAt: startedAt,
        staleError: missingReason,
      };
    }
  }

  const nextRefreshError =
    missingCount > 0
      ? partialError?.trim() ||
        `本轮批量刷新有 ${missingCount} 只标的未返回报价（点击重试）`
      : staleQuoteError;

  if (startedAt < store.lastBatchStartedAt) {
    return { ...store, byKey: nextByKey };
  }
  return {
    byKey: nextByKey,
    batchSeq: store.batchSeq + 1,
    lastBatchStartedAt: startedAt,
    lastRefreshAt: acceptedCount > 0 ? fetchedAt : store.lastRefreshAt,
    lastRefreshError: nextRefreshError,
    tradingSession,
  };
}

/**
 * A failed batch can stale only the quotes it requested, and cannot supersede
 * a newer attempt for the same instrument.
 */
export function markQuotesRefreshError(
  store: QuotesStore,
  error: string,
  requestedKeys: readonly string[],
  startedAt: number,
): QuotesStore {
  const nextByKey = { ...store.byKey };
  let appliesToCurrentQuote = false;
  for (const key of requestedKeys) {
    const entry = nextByKey[key];
    if (entry && startedAt < entry.refreshStartedAt) continue;
    appliesToCurrentQuote = true;
    if (entry) {
      nextByKey[key] = {
        ...entry,
        refreshStartedAt: startedAt,
        staleError: error,
      };
    }
  }
  if (!appliesToCurrentQuote || startedAt < store.lastBatchStartedAt) {
    return { ...store, byKey: nextByKey };
  }
  return {
    ...store,
    byKey: nextByKey,
    lastBatchStartedAt: startedAt,
    lastRefreshError: error,
  };
}

export function formatAlertRuleOperator(ruleType: AlertRuleType): string {
  switch (ruleType) {
    case "price_above":
      return "≥";
    case "price_below":
      return "≤";
    case "change_pct_up":
      return "涨幅 ≥";
    case "change_pct_down":
      return "跌幅 ≥";
  }
}

export function formatAlertRuleThreshold(
  ruleType: AlertRuleType,
  threshold: number,
): string {
  if (ruleType === "change_pct_up" || ruleType === "change_pct_down") {
    return `${formatAlertRuleOperator(ruleType)} ${threshold.toFixed(2)}%`;
  }
  return `${formatAlertRuleOperator(ruleType)} ${threshold.toFixed(2)} 元`;
}

export function formatAlertRuleLabel(ruleType: AlertRuleType): string {
  switch (ruleType) {
    case "price_above":
      return "股价涨破目标价";
    case "price_below":
      return "股价跌破目标价";
    case "change_pct_up":
      return "日涨幅达到阈值";
    case "change_pct_down":
      return "日跌幅达到阈值";
  }
}
