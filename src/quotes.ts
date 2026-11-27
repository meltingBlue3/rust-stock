import { isMinutePeriod } from "./kline.ts";
import type {
  Adjust,
  AlertRuleType,
  AllMarketSessions,
  ExtendedQuote,
  Instrument,
  MarketSessionInfo,
  Quote,
} from "./types.ts";

export type QuickIndexItem = Instrument & {
  shortLabel: string;
};

export const QUICK_INDEXES: ReadonlyArray<QuickIndexItem> = [
  {
    market: "SH",
    kind: "index",
    symbol: "000001",
    name: "上证指数",
    shortLabel: "上证",
    currency: "",
    priceDecimals: 2,
    volumeUnit: "手",
    timezone: "Asia/Shanghai",
  },
  {
    market: "SZ",
    kind: "index",
    symbol: "399006",
    name: "创业板指",
    shortLabel: "创业板",
    currency: "",
    priceDecimals: 2,
    volumeUnit: "手",
    timezone: "Asia/Shanghai",
  },
  {
    market: "SH",
    kind: "index",
    symbol: "000688",
    name: "科创50",
    shortLabel: "科创50",
    currency: "",
    priceDecimals: 2,
    volumeUnit: "手",
    timezone: "Asia/Shanghai",
  },
  {
    market: "BJ",
    kind: "index",
    symbol: "899050",
    name: "北证50",
    shortLabel: "北证50",
    currency: "",
    priceDecimals: 2,
    volumeUnit: "手",
    timezone: "Asia/Shanghai",
  },
];

export type WatchlistFilter = "ALL" | "CN" | "HK" | "US" | "IDX" | "ETF";

export const WATCHLIST_FILTERS: ReadonlyArray<{
  value: WatchlistFilter;
  label: string;
}> = [
  { value: "ALL", label: "全部" },
  { value: "CN", label: "沪深北" },
  { value: "HK", label: "港股" },
  { value: "US", label: "美股" },
  { value: "IDX", label: "指数" },
  { value: "ETF", label: "ETF" },
];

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
  const m = item.market.toUpperCase();
  if (m === "GLOBAL") {
    return item.symbol;
  }
  return `${item.symbol}.${m}`;
}

export function matchesWatchlistFilter(
  item: Pick<Instrument, "market" | "kind">,
  filter: WatchlistFilter,
): boolean {
  if (filter === "ALL") return true;
  const m = item.market.toUpperCase();
  const k = item.kind.toLowerCase();
  switch (filter) {
    case "IDX":
      return k === "index";
    case "ETF":
      return k === "etf";
    case "CN":
      return k === "stock" && (m === "SH" || m === "SZ" || m === "BJ");
    case "HK":
      return k === "stock" && m === "HK";
    case "US":
      return k === "stock" && m === "US";
  }
}

export function instrumentCurrency(
  item: Pick<Instrument, "market" | "kind" | "currency">,
): string {
  if (item.currency !== undefined) return item.currency;
  if (item.kind === "index") return "";
  switch (item.market.toUpperCase()) {
    case "SH":
    case "SZ":
    case "BJ":
      return "CNY";
    case "HK":
      return "HKD";
    case "US":
      return "USD";
    default:
      return "";
  }
}

export function currencyPrefix(currency: string): string {
  switch (currency.toUpperCase()) {
    case "CNY":
      return "¥";
    case "HKD":
      return "HK$";
    case "USD":
      return "$";
    default:
      return "";
  }
}

export function currencyUnitLabel(currency: string): string {
  switch (currency.toUpperCase()) {
    case "CNY":
      return "元";
    case "HKD":
      return "HK$";
    case "USD":
      return "USD";
    default:
      return "点";
  }
}

export function instrumentPriceDecimals(
  item: Pick<Instrument, "kind" | "priceDecimals">,
  quote?: Pick<Quote, "priceDecimals"> | null,
): number {
  if (quote?.priceDecimals !== undefined) return quote.priceDecimals;
  if (item.priceDecimals !== undefined) return item.priceDecimals;
  return item.kind === "etf" ? 3 : 2;
}

export function alertPriceDecimals(
  item: Pick<Instrument, "market" | "kind" | "priceDecimals">,
  value: number,
): number {
  const scaled = value * 100;
  return item.market === "HK" && Math.abs(scaled - Math.round(scaled)) > 1e-8
    ? 3
    : instrumentPriceDecimals(item);
}

export function instrumentHasOrderbook(
  item: Pick<Instrument, "market" | "kind">,
  quote?: Pick<Quote, "hasOrderbook"> | null,
): boolean {
  if (quote?.hasOrderbook !== undefined) return quote.hasOrderbook;
  const m = item.market.toUpperCase();
  return (
    (m === "SH" || m === "SZ" || m === "BJ") &&
    (item.kind === "stock" || item.kind === "etf")
  );
}

export function instrumentDefaultAdjust(
  item: Pick<Instrument, "market" | "kind">,
): Adjust {
  const m = item.market.toUpperCase();
  if (
    item.kind === "etf" ||
    item.kind === "index" ||
    m === "HK" ||
    m === "US" ||
    m === "CSI" ||
    m === "GLOBAL"
  ) {
    return "none";
  }
  return "qfq";
}

export function instrumentHidesAdjust(
  item: Pick<Instrument, "kind"> & Partial<Pick<Instrument, "market">>,
  period = "101",
): boolean {
  if (isMinutePeriod(period)) {
    return true;
  }
  if (item.kind === "etf") {
    return true;
  }
  if (item.kind === "index") {
    return item.market?.toUpperCase() !== "CSI";
  }
  return false;
}

export function formatMoneyPrice(
  value: number | null | undefined,
  currency: string,
  decimals = 2,
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const formatted = new Intl.NumberFormat("zh-CN", {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  }).format(value);
  const prefix = currencyPrefix(currency);
  return prefix ? `${prefix}${formatted}` : formatted;
}

export function formatExtendedHoursSummary(
  ext: ExtendedQuote,
  decimals = 2,
): string {
  const priceStr = `$${ext.price.toFixed(decimals)}`;
  const pctStr =
    ext.changePercent !== null && Number.isFinite(ext.changePercent)
      ? ` (${ext.changePercent > 0 ? "+" : ""}${ext.changePercent.toFixed(2)}%)`
      : "";
  const timeStr = ext.time.trim() ? ` · ${ext.time.trim()}` : "";
  return `${ext.label} ${priceStr}${pctStr}${timeStr}`;
}

export function formatTimezoneLabel(
  timezone?: string,
  session?: MarketSessionInfo | null,
): string {
  switch (timezone) {
    case "Asia/Shanghai":
      return "CST (UTC+8)";
    case "Asia/Hong_Kong":
      return "HKT (UTC+8)";
    case "America/New_York":
      if (session?.timezoneAbbr === "EDT") return "EDT (UTC-4 夏令时)";
      if (session?.timezoneAbbr === "EST") return "EST (UTC-5)";
      return "ET (美东)";
    case "Asia/Tokyo":
      return "JST (UTC+9)";
    case "Asia/Seoul":
      return "KST (UTC+9)";
    case "Europe/London":
      return "London";
    case "Europe/Berlin":
      return "Berlin";
    case "Europe/Paris":
      return "Paris";
    default:
      return timezone || "CST (UTC+8)";
  }
}

export function formatProvenanceTimezoneShort(
  timezone?: string,
  session?: MarketSessionInfo | null,
): string {
  switch (timezone) {
    case "Asia/Shanghai":
      return "北京";
    case "Asia/Hong_Kong":
      return "香港";
    case "America/New_York":
      return session?.timezoneAbbr || "美东";
    case "Asia/Tokyo":
      return "东京";
    case "Asia/Seoul":
      return "首尔";
    case "Europe/London":
      return "伦敦";
    case "Europe/Berlin":
      return "法兰克福";
    case "Europe/Paris":
      return "巴黎";
    default:
      return "北京";
  }
}

export function selectMarketSessionForInstrument(
  sessions: AllMarketSessions | null | undefined,
  item: Pick<Instrument, "market" | "symbol"> | null | undefined,
): MarketSessionInfo | null {
  if (!sessions || !item) return null;
  const m = item.market.toUpperCase();
  if (m === "HK") return sessions.hk;
  if (m === "US") return sessions.us;
  if (m === "GLOBAL") {
    const sym = item.symbol.toUpperCase();
    if (sym === "100.HSI" || sym === "100.HSTECH" || sym === "100.HSCEI") {
      return sessions.hk;
    }
    if (
      sym === "100.DJIA" ||
      sym === "100.SPX" ||
      sym === "100.NDX" ||
      sym === "100.IXIC"
    ) {
      return sessions.us;
    }
    return null;
  }
  return ["SH", "SZ", "BJ", "CSI"].includes(m) ? sessions.cn : null;
}

export function marketBadgeInfo(
  item: Pick<Instrument, "market" | "kind">,
): { short: string; full: string; cssClass: string } {
  const m = item.market.toUpperCase();
  const k = item.kind.toLowerCase();
  if (k === "etf") {
    return {
      short: "ETF",
      full: m === "SH" ? "沪市场内 ETF" : "深市场内 ETF",
      cssClass: "etf",
    };
  }
  if (k === "index") {
    if (m === "CSI") return { short: "中证", full: "中证指数", cssClass: "idx" };
    if (m === "GLOBAL") return { short: "海外", full: "海外指数", cssClass: "idx" };
    if (m === "SH") return { short: "指数", full: "沪市指数", cssClass: "idx" };
    if (m === "SZ") return { short: "指数", full: "深市指数", cssClass: "idx" };
    if (m === "BJ") return { short: "指数", full: "北证指数", cssClass: "idx" };
    return { short: "指数", full: "指数", cssClass: "idx" };
  }
  switch (m) {
    case "SZ":
      return { short: "深", full: "深市 A 股", cssClass: "sz" };
    case "SH":
      return { short: "沪", full: "沪市 A 股", cssClass: "sh" };
    case "BJ":
      return { short: "北", full: "北交所", cssClass: "bj" };
    case "HK":
      return { short: "港", full: "港股", cssClass: "hk" };
    case "US":
      return { short: "美", full: "美股", cssClass: "us" };
    default:
      return { short: m, full: m, cssClass: "sz" };
  }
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
  if (!incoming.tradingDate || !incoming.time) {
    return !existing.tradingDate || !existing.time;
  }
  if (!existing.tradingDate || !existing.time) return true;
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
  currency = "CNY",
  decimals = 2,
): string {
  if (ruleType === "change_pct_up" || ruleType === "change_pct_down") {
    return `${formatAlertRuleOperator(ruleType)} ${threshold.toFixed(2)}%`;
  }
  const op = formatAlertRuleOperator(ruleType);
  switch (currency.toUpperCase()) {
    case "HKD":
      return `${op} HK$${threshold.toFixed(decimals)}`;
    case "USD":
      return `${op} $${threshold.toFixed(decimals)}`;
    case "":
      return `${op} ${threshold.toFixed(decimals)} 点`;
    default:
      return `${op} ${threshold.toFixed(decimals)} 元`;
  }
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
