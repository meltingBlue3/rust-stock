import type { AlertRuleType, Instrument, Quote } from "./types.ts";

export type QuoteEntry = {
  quote: Quote;
  updatedAt: string;
  staleError: string | null;
};

export type QuotesStore = {
  byKey: Record<string, QuoteEntry>;
  batchSeq: number;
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
): QuotesStore {
  const key = instrumentKey(quote);
  const existing = store.byKey[key];
  if (existing && !isQuoteNotOlder(quote, existing.quote)) {
    return store;
  }
  return {
    ...store,
    byKey: {
      ...store.byKey,
      [key]: {
        quote,
        updatedAt,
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
): QuotesStore {
  const nextByKey: Record<string, QuoteEntry> = { ...store.byKey };
  for (const quote of quotes) {
    const key = instrumentKey(quote);
    const existing = nextByKey[key];
    if (existing && !isQuoteNotOlder(quote, existing.quote)) {
      continue;
    }
    nextByKey[key] = {
      quote,
      updatedAt: fetchedAt,
      staleError: null,
    };
  }
  return {
    byKey: nextByKey,
    batchSeq: store.batchSeq + 1,
    lastRefreshAt: fetchedAt,
    lastRefreshError: null,
    tradingSession,
  };
}

/**
 * Preserves every existing valid quote on refresh error so prices are never
 * blanked out or fabricated as `0.00`.
 */
export function markQuotesRefreshError(
  store: QuotesStore,
  error: string,
  attemptedAt: string,
): QuotesStore {
  const nextByKey: Record<string, QuoteEntry> = {};
  for (const [key, entry] of Object.entries(store.byKey)) {
    nextByKey[key] = {
      ...entry,
      staleError: error,
    };
  }
  return {
    ...store,
    byKey: nextByKey,
    lastRefreshError: error,
    lastRefreshAt: store.lastRefreshAt ?? attemptedAt,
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
