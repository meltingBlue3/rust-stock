import type { Adjust, DailyBar, DailyKLinePage, PeriodCode } from "./types.ts";

export const UP_COLOR = "#dc2e3c";
export const DOWN_COLOR = "#0c9463";
export const UP_VOLUME_COLOR = "rgba(220, 46, 60, 0.52)";
export const DOWN_VOLUME_COLOR = "rgba(12, 148, 99, 0.52)";

export const DEFAULT_INITIAL_LIMIT = 800;
export const DEFAULT_PAGE_LIMIT = 400;
export const MAX_DEEP_BARS = 8000;
export const INITIAL_VISIBLE_BARS = 90;
export const RIGHT_LOGICAL_GAP = 3;
export const LEFT_EDGE_TRIGGER_BARS = 15;

export type PeriodOption = {
  code: PeriodCode;
  label: string;
  shortLabel: string;
  limit: number;
  isMinute: boolean;
  group: "minute" | "daily" | "extra";
};

export const PRIMARY_PERIOD_OPTIONS: ReadonlyArray<PeriodOption> = [
  { code: "1", label: "1分", shortLabel: "1分", limit: 1000, isMinute: true, group: "minute" },
  { code: "5", label: "5分", shortLabel: "5分", limit: 600, isMinute: true, group: "minute" },
  { code: "15", label: "15分", shortLabel: "15分", limit: 500, isMinute: true, group: "minute" },
  { code: "30", label: "30分", shortLabel: "30分", limit: 500, isMinute: true, group: "minute" },
  { code: "60", label: "60分", shortLabel: "60分", limit: 500, isMinute: true, group: "minute" },
  { code: "101", label: "日K", shortLabel: "日K", limit: 800, isMinute: false, group: "daily" },
  { code: "102", label: "周K", shortLabel: "周K", limit: 520, isMinute: false, group: "daily" },
  { code: "103", label: "月K", shortLabel: "月K", limit: 240, isMinute: false, group: "daily" },
  { code: "104", label: "季K", shortLabel: "季K", limit: 120, isMinute: false, group: "daily" },
  { code: "106", label: "年K", shortLabel: "年K", limit: 40, isMinute: false, group: "daily" },
];

export const EXTRA_AGGREGATED_PERIOD_OPTIONS: ReadonlyArray<PeriodOption> = [
  { code: "10", label: "10分 (1m×10)", shortLabel: "10分", limit: 500, isMinute: true, group: "extra" },
  { code: "120", label: "120分 (60m×2)", shortLabel: "120分", limit: 400, isMinute: true, group: "extra" },
  { code: "105", label: "半年K (周×26)", shortLabel: "半年", limit: 80, isMinute: false, group: "extra" },
];

export const ALL_PERIOD_OPTIONS: ReadonlyArray<PeriodOption> = [
  ...PRIMARY_PERIOD_OPTIONS,
  ...EXTRA_AGGREGATED_PERIOD_OPTIONS,
];

const MINUTE_PERIOD_SET = new Set(["1", "5", "10", "15", "30", "60", "120"]);

export function isMinutePeriod(period: string): boolean {
  return MINUTE_PERIOD_SET.has(period);
}

export function isDailyLikePeriod(period: string): boolean {
  return !isMinutePeriod(period);
}

export function defaultLimitForPeriod(period: string): number {
  return (
    ALL_PERIOD_OPTIONS.find((item) => item.code === period)?.limit ??
    DEFAULT_INITIAL_LIMIT
  );
}

/**
 * Computes the reload bar count when switching to a fallback source mid-pagination,
 * preserving all already-browsed history plus the earlier page that triggered the switch.
 */
export function computeSourceSwitchReloadLimit(
  loadedBarCount: number,
  initialLimit = DEFAULT_INITIAL_LIMIT,
  pageLimit = DEFAULT_PAGE_LIMIT,
): number {
  const safeLoaded = Math.max(0, Math.floor(loadedBarCount));
  return Math.min(MAX_DEEP_BARS, Math.max(initialLimit, safeLoaded + pageLimit));
}

export const ADJUST_OPTIONS: ReadonlyArray<{ value: Adjust; label: string }> = [
  { value: "qfq", label: "前复权" },
  { value: "hfq", label: "后复权" },
  { value: "none", label: "不复权" },
];

export type LogicalRange = {
  from: number;
  to: number;
};

export type MergeDailyBarsResult = {
  bars: DailyBar[];
  addedCount: number;
  prependedCount: number;
  oldestTradingDate: string | null;
  latestTradingDate: string | null;
};

export type ChartTimeValue = string | number;

export type CandlePoint = {
  time: ChartTimeValue;
  open: number;
  high: number;
  low: number;
  close: number;
};

export type VolumePoint = {
  time: ChartTimeValue;
  value: number;
  color: string;
};

export type KlineUpdateMeta = {
  seq: number;
  kind: "initial" | "prepend" | "refresh";
  prependedCount: number;
  origin: "drag" | "button";
};

export type PageFeedback = {
  type: "idle" | "loading" | "success" | "exhausted" | "error";
  text: string;
};

/**
 * Metadata strictly representing the currently loaded `bars` series.
 * Only populated or updated after a successful response.
 */
export type LoadedSeriesMeta = {
  code: string;
  instrumentKey: string;
  period: string;
  barTimeFormat: "date" | "datetime";
  volumeUnit: string;
  priceDecimals: number;
  timezone: string;
  synthetic: boolean;
  source: string;
  pinnedSource: string | null;
  sourceLabel: string;
  host: string | null;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  oldestTradingDate: string | null;
  latestTradingDate: string | null;
  nextBeforeDate: string | null;
  nextBeforeCursor: string | null;
  hasMore: boolean;
};

export type KlineViewState = {
  requestedPeriod: PeriodCode;
  requestedAdjust: Adjust;
  bars: DailyBar[];
  loaded: LoadedSeriesMeta | null;
  updateMeta: KlineUpdateMeta;
  loadingInitial: boolean;
  loadingMore: boolean;
  initialError: string;
  pageError: string;
  pageErrorRequiresReload: boolean;
  pageErrorReloadSource: string | null;
  pageErrorReloadSourceLabel: string | null;
  pageFeedback: PageFeedback;
};

export type PageAppendCompatibility =
  | { compatible: true }
  | {
      compatible: false;
      reason:
        | "code"
        | "instrumentKey"
        | "period"
        | "source"
        | "actualAdjust"
        | "synthetic";
      message: string;
      reloadSource?: string;
      reloadSourceLabel?: string;
    };

const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;
const ISO_DATETIME_PATTERN = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/;

const priceFormatter = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});

const priceFormatter3 = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 3,
  maximumFractionDigits: 3,
});

const integerFormatter = new Intl.NumberFormat("zh-CN", {
  maximumFractionDigits: 0,
});

function isValidBarTimestamp(value: string): boolean {
  return ISO_DATE_PATTERN.test(value) || ISO_DATETIME_PATTERN.test(value);
}

function isValidDailyBar(bar: DailyBar): boolean {
  return (
    isValidBarTimestamp(bar.tradingDate) &&
    Number.isFinite(bar.open) &&
    Number.isFinite(bar.high) &&
    Number.isFinite(bar.low) &&
    Number.isFinite(bar.close) &&
    Number.isFinite(bar.volume)
  );
}

export function createEmptyKlineState(
  adjust: Adjust = "qfq",
  period: PeriodCode = "101",
): KlineViewState {
  return {
    requestedPeriod: period,
    requestedAdjust: adjust,
    bars: [],
    loaded: null,
    updateMeta: { seq: 0, kind: "initial", prependedCount: 0, origin: "button" },
    loadingInitial: false,
    loadingMore: false,
    initialError: "",
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback: { type: "idle", text: "" },
  };
}

export function beginStockSwitchKlineRequest(
  prev: KlineViewState,
  adjust: Adjust,
  period: PeriodCode = prev.requestedPeriod,
): KlineViewState {
  return {
    requestedPeriod: period,
    requestedAdjust: adjust,
    bars: [],
    loaded: null,
    updateMeta: {
      seq: prev.updateMeta.seq + 1,
      kind: "initial",
      prependedCount: 0,
      origin: "button",
    },
    loadingInitial: true,
    loadingMore: false,
    initialError: "",
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback: { type: "idle", text: "" },
  };
}

export function hasLoadedAdjustMismatch(
  loaded: LoadedSeriesMeta | null,
): boolean {
  return loaded !== null && loaded.actualAdjust !== loaded.requestedAdjust;
}

export function beginInitialKlineRequest(
  prev: KlineViewState,
  adjust: Adjust,
  period: PeriodCode = prev.requestedPeriod,
): KlineViewState {
  const periodLabel = formatPeriodLabel(period);
  const adjustPrefix = isMinutePeriod(period) ? "" : formatAdjustLabel(adjust);
  return {
    ...prev,
    requestedPeriod: period,
    requestedAdjust: adjust,
    loadingInitial: true,
    loadingMore: false,
    initialError: "",
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback:
      prev.bars.length > 0
        ? {
            type: "loading",
            text: `正在加载${adjustPrefix}${periodLabel}…`,
          }
        : { type: "idle", text: "" },
  };
}

export function applyInitialKlineSuccess(
  prev: KlineViewState,
  page: DailyKLinePage,
  pinnedSource?: string,
): KlineViewState {
  const merged = mergeDailyBars([], page.bars);
  const hasMore = page.hasMore && merged.bars.length > 0;
  const barTimeFormat: "date" | "datetime" =
    page.barTimeFormat ?? (isMinutePeriod(page.period) ? "datetime" : "date");
  const nextCursor = hasMore
    ? (page.nextBeforeCursor ??
      page.nextBeforeDate ??
      (merged.oldestTradingDate
        ? computeNextBeforeCursor(merged.oldestTradingDate, page.period)
        : null))
    : null;
  const requestedPeriod = (page.period as PeriodCode) || prev.requestedPeriod;

  return {
    requestedPeriod,
    requestedAdjust: page.requestedAdjust,
    bars: merged.bars,
    loaded: {
      code: page.code,
      instrumentKey: page.instrumentKey ?? "",
      period: page.period,
      barTimeFormat,
      volumeUnit: page.volumeUnit ?? "股",
      priceDecimals: page.priceDecimals ?? 2,
      timezone: page.timezone ?? "Asia/Shanghai",
      synthetic: Boolean(page.synthetic),
      source: page.source,
      pinnedSource: pinnedSource ?? null,
      sourceLabel: page.sourceLabel,
      host: page.host,
      requestedAdjust: page.requestedAdjust,
      actualAdjust: page.actualAdjust,
      oldestTradingDate: merged.oldestTradingDate ?? page.oldestTradingDate,
      latestTradingDate: merged.latestTradingDate ?? page.latestTradingDate,
      nextBeforeDate: nextCursor,
      nextBeforeCursor: nextCursor,
      hasMore,
    },
    updateMeta: {
      seq: prev.updateMeta.seq + 1,
      kind: "initial",
      prependedCount: 0,
      origin: "button",
    },
    loadingInitial: false,
    loadingMore: false,
    initialError: "",
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback:
      !hasMore && merged.bars.length > 0
        ? {
            type: "exhausted",
            text: `已加载全部 ${merged.bars.length} 根${formatPeriodLabel(page.period)}`,
          }
        : { type: "idle", text: "" },
  };
}

/**
 * On initial/switch failure: preserves existing `bars` and `loaded` ONLY when
 * refreshing the exact same instrument, period, and loaded adjust口径; otherwise clears
 * both `bars` and `loaded` so stale stock/period/adjust/source/as-of metadata is never shown.
 */
export function applyInitialKlineFailure(
  prev: KlineViewState,
  adjust: Adjust,
  errorMessage: string,
  targetCode?: string,
  period: PeriodCode = prev.requestedPeriod,
): KlineViewState {
  const sameInstrument =
    targetCode === undefined ||
    (prev.loaded !== null &&
      (prev.loaded.code.toUpperCase() === targetCode.trim().toUpperCase() ||
        (prev.loaded.instrumentKey !== "" &&
          prev.loaded.instrumentKey.toUpperCase() ===
            targetCode.trim().toUpperCase())));
  const samePeriod = prev.loaded !== null && prev.loaded.period === period;
  const canKeepExisting =
    sameInstrument &&
    samePeriod &&
    prev.bars.length > 0 &&
    prev.loaded !== null &&
    prev.loaded.requestedAdjust === adjust &&
    prev.loaded.actualAdjust === adjust;

  return {
    ...prev,
    requestedPeriod: period,
    requestedAdjust: adjust,
    bars: canKeepExisting ? prev.bars : [],
    loaded: canKeepExisting ? prev.loaded : null,
    updateMeta: canKeepExisting
      ? prev.updateMeta
      : {
          seq: prev.updateMeta.seq + 1,
          kind: "initial",
          prependedCount: 0,
          origin: "button",
        },
    loadingInitial: false,
    loadingMore: false,
    initialError: errorMessage,
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback: { type: "idle", text: "" },
  };
}

/**
 * 5-dimension pagination compatibility guard (`PHASE3-DESIGN.md` §2.1):
 * Only allows prepending an earlier history page when `(instrumentKey/code, period,
 * source, actualAdjust, synthetic)` ALL match the currently loaded series.
 */
export function checkPageAppendCompatibility(
  loaded: Pick<
    LoadedSeriesMeta,
    "code" | "period" | "source" | "sourceLabel" | "actualAdjust"
  > &
    Partial<Pick<LoadedSeriesMeta, "instrumentKey" | "synthetic">>,
  incoming: Pick<
    DailyKLinePage,
    "code" | "period" | "source" | "sourceLabel" | "actualAdjust"
  > &
    Partial<Pick<DailyKLinePage, "instrumentKey" | "synthetic">>,
): PageAppendCompatibility {
  if (loaded.code !== incoming.code) {
    return {
      compatible: false,
      reason: "code",
      message: `分页返回的标的（${incoming.code}）与当前图表（${loaded.code}）不一致，已阻止合并。`,
    };
  }
  if (
    loaded.instrumentKey &&
    incoming.instrumentKey &&
    loaded.instrumentKey !== incoming.instrumentKey
  ) {
    return {
      compatible: false,
      reason: "instrumentKey",
      message: `分页返回的标的身份（${incoming.instrumentKey}）与当前图表（${loaded.instrumentKey}）不一致，已阻止合并。`,
    };
  }
  if (loaded.period !== incoming.period) {
    return {
      compatible: false,
      reason: "period",
      message: `分页返回的周期（${formatPeriodLabel(incoming.period)}）与当前图表（${formatPeriodLabel(loaded.period)}）不一致，已阻止合并。`,
    };
  }
  if (loaded.source !== incoming.source) {
    return {
      compatible: false,
      reason: "source",
      message: `分页返回来源由「${loaded.sourceLabel}」切至「${incoming.sourceLabel}」，为避免混源拼接，请重新加载同口径序列。`,
      reloadSource: incoming.source,
      reloadSourceLabel: incoming.sourceLabel,
    };
  }
  if (loaded.actualAdjust !== incoming.actualAdjust) {
    return {
      compatible: false,
      reason: "actualAdjust",
      message: `分页返回的实际复权由「${formatAdjustLabel(loaded.actualAdjust)}」变为「${formatAdjustLabel(incoming.actualAdjust)}」，为避免混口径拼接，请重新加载同口径序列。`,
      reloadSource: incoming.source,
      reloadSourceLabel: incoming.sourceLabel,
    };
  }
  if (Boolean(loaded.synthetic) !== Boolean(incoming.synthetic)) {
    return {
      compatible: false,
      reason: "synthetic",
      message: "分页返回的合成口径（净值合成 vs 真实成交）与当前图表不一致，已阻止合并。",
      reloadSource: incoming.source,
      reloadSourceLabel: incoming.sourceLabel,
    };
  }
  return { compatible: true };
}

export function applyEarlierKlineSuccess(
  prev: KlineViewState,
  page: DailyKLinePage,
  origin: "drag" | "button",
): KlineViewState {
  if (!prev.loaded) {
    return {
      ...prev,
      loadingMore: false,
    };
  }

  const compat = checkPageAppendCompatibility(prev.loaded, page);
  const exhausted = page.bars.length === 0 && !page.hasMore;
  if (
    !compat.compatible &&
    (!exhausted ||
      compat.reason === "code" ||
      compat.reason === "instrumentKey" ||
      compat.reason === "period")
  ) {
    return {
      ...prev,
      loadingMore: false,
      pageError: compat.message,
      pageErrorRequiresReload: true,
      pageErrorReloadSource: compat.reloadSource ?? null,
      pageErrorReloadSourceLabel: compat.reloadSourceLabel ?? null,
      pageFeedback: {
        type: "error",
        text: "分页口径变化，请重新加载同口径序列",
      },
    };
  }

  const merged = mergeDailyBars(prev.bars, page.bars);
  if (merged.addedCount === 0) {
    return {
      ...prev,
      loaded: {
        ...prev.loaded,
        host: compat.compatible ? (page.host ?? prev.loaded.host) : prev.loaded.host,
        nextBeforeDate: null,
        nextBeforeCursor: null,
        hasMore: false,
      },
      loadingMore: false,
      pageError: "",
      pageErrorRequiresReload: false,
      pageErrorReloadSource: null,
      pageErrorReloadSourceLabel: null,
      pageFeedback: {
        type: "exhausted",
        text: `暂无更早数据（最早 ${prev.loaded.oldestTradingDate ?? "—"} · 共 ${prev.bars.length} 根）`,
      },
    };
  }

  const nextCursor = page.hasMore
    ? (page.nextBeforeCursor ??
      page.nextBeforeDate ??
      (merged.oldestTradingDate
        ? computeNextBeforeCursor(merged.oldestTradingDate, prev.loaded.period)
        : null))
    : null;
  const stillHasMore = page.hasMore && nextCursor !== null;

  return {
    ...prev,
    bars: merged.bars,
    loaded: {
      ...prev.loaded,
      host: page.host ?? prev.loaded.host,
      priceDecimals: Math.max(prev.loaded.priceDecimals, page.priceDecimals ?? 2),
      oldestTradingDate: merged.oldestTradingDate,
      latestTradingDate: merged.latestTradingDate,
      nextBeforeDate: nextCursor,
      nextBeforeCursor: nextCursor,
      hasMore: stillHasMore,
    },
    updateMeta: {
      seq: prev.updateMeta.seq + 1,
      kind: "prepend",
      prependedCount: merged.prependedCount,
      origin,
    },
    loadingMore: false,
    pageError: "",
    pageErrorRequiresReload: false,
    pageErrorReloadSource: null,
    pageErrorReloadSourceLabel: null,
    pageFeedback: stillHasMore
      ? {
          type: "success",
          text: `✓ 已追加 ${merged.addedCount} 根（至 ${merged.oldestTradingDate}，共 ${merged.bars.length} 根）`,
        }
      : {
          type: "exhausted",
          text: `✓ 已追加 ${merged.addedCount} 根至最早记录（${merged.oldestTradingDate}，共 ${merged.bars.length} 根）`,
        },
  };
}

export function applyLiveKlineSuccess(prev: KlineViewState, page: DailyKLinePage): KlineViewState {
  const loaded = prev.loaded;
  if (!loaded || !checkPageAppendCompatibility(loaded, page).compatible ||
      page.timezone !== loaded.timezone || !page.bars.length || prev.loadingInitial || prev.loadingMore) return prev;
  const newest = prev.bars[prev.bars.length - 1]?.tradingDate;
  if (newest && page.bars[page.bars.length - 1].tradingDate < newest) return prev;
  const oldest = prev.bars[0]?.tradingDate;
  const fresh = oldest ? page.bars.filter((bar) => bar.tradingDate >= oldest) : page.bars;
  const merged = mergeDailyBars(fresh, prev.bars);
  if (merged.bars.length > 8000) return prev;
  if (merged.bars.length === prev.bars.length) {
    if (merged.bars.every((row, i) => {
      const old = prev.bars[i];
      return row === old || (row.tradingDate === old.tradingDate && row.open === old.open && row.high === old.high &&
        row.low === old.low && row.close === old.close && row.volume === old.volume && row.amount === old.amount &&
        row.turnoverRate === old.turnoverRate);
    })) return prev;
  }
  return {
    ...prev, bars: merged.bars, initialError: "",
    loaded: { ...loaded, latestTradingDate: merged.latestTradingDate, host: page.host },
    updateMeta: { ...prev.updateMeta, seq: prev.updateMeta.seq + 1, kind: "refresh" },
  };
}

/**
 * Merges incoming K-line bars into the loaded history in strict ascending
 * `tradingDate` order (supporting both `YYYY-MM-DD` and `YYYY-MM-DD HH:MM`) without duplicates.
 */
export function mergeDailyBars(
  existing: readonly DailyBar[],
  incoming: readonly DailyBar[],
): MergeDailyBarsResult {
  const byDate = new Map<string, DailyBar>();
  for (const bar of existing) {
    if (isValidDailyBar(bar) && !byDate.has(bar.tradingDate)) {
      byDate.set(bar.tradingDate, bar);
    }
  }

  let existingOldest: string | null = null;
  for (const date of byDate.keys()) {
    if (existingOldest === null || date < existingOldest) {
      existingOldest = date;
    }
  }

  let addedCount = 0;
  let prependedCount = 0;
  for (const bar of incoming) {
    if (!isValidDailyBar(bar) || byDate.has(bar.tradingDate)) {
      continue;
    }
    byDate.set(bar.tradingDate, bar);
    addedCount += 1;
    if (existingOldest !== null && bar.tradingDate < existingOldest) {
      prependedCount += 1;
    }
  }

  const bars = Array.from(byDate.values()).sort((a, b) =>
    a.tradingDate.localeCompare(b.tradingDate),
  );

  return {
    bars,
    addedCount,
    prependedCount,
    oldestTradingDate: bars[0]?.tradingDate ?? null,
    latestTradingDate: bars[bars.length - 1]?.tradingDate ?? null,
  };
}

function roundToDecimals(value: number, decimals: number): number {
  const factor = 10 ** decimals;
  const rounded = Math.round(value * factor) / factor;
  return Object.is(rounded, -0) ? 0 : rounded;
}

/**
 * Client-side K-line bar aggregator matching backend `aggregate_bars_every_n` and
 * legacy `AggregateKLineEveryN` (`10m = 1m×10`, `120m = 60m×2`, `105 = 102×26`).
 */
export function aggregateKlineBars(
  bars: readonly DailyBar[],
  factor: number,
  priceDecimals = 2,
): DailyBar[] {
  if (factor < 2 || bars.length === 0) {
    return [...bars];
  }
  const out: DailyBar[] = [];
  let prevClose: number | null = null;

  for (let i = 0; i < bars.length; i += factor) {
    const chunk = bars.slice(i, i + factor);
    const first = chunk[0];
    const last = chunk[chunk.length - 1];
    let high = -Infinity;
    let low = Infinity;
    let volume = 0;
    let amount = 0;

    for (const item of chunk) {
      if (item.high > high) high = item.high;
      if (item.low < low) low = item.low;
      volume += Math.max(0, item.volume);
      amount += Math.max(0, item.amount);
    }

    const close = roundToDecimals(last.close, priceDecimals);
    const changeValue =
      prevClose !== null && prevClose > 0
        ? roundToDecimals(close - prevClose, priceDecimals)
        : null;
    const changePercent =
      prevClose !== null && prevClose > 0
        ? roundToDecimals(((close - prevClose) / prevClose) * 100, 2)
        : null;
    const amplitude =
      prevClose !== null && prevClose > 0
        ? roundToDecimals(((high - low) / prevClose) * 100, 2)
        : null;
    prevClose = close;

    out.push({
      tradingDate: last.tradingDate,
      open: roundToDecimals(first.open, priceDecimals),
      high: roundToDecimals(high, priceDecimals),
      low: roundToDecimals(low, priceDecimals),
      close,
      volume: Math.round(volume),
      amount: roundToDecimals(amount, 2),
      turnoverRate: last.turnoverRate,
      changeValue,
      changePercent,
      amplitude,
      volumeRatio: null,
    });
  }

  for (let i = 5; i < out.length; i += 1) {
    const curVol = out[i].volume;
    if (curVol <= 0) continue;
    let sum = 0;
    let valid = 0;
    for (let j = i - 5; j < i; j += 1) {
      if (out[j].volume > 0) {
        sum += out[j].volume;
        valid += 1;
      }
    }
    if (valid > 0) {
      const avg = sum / valid;
      if (avg > 0) {
        out[i].volumeRatio = roundToDecimals(curVol / avg, 2);
      }
    }
  }

  return out;
}

export function aggregatePeriodBars(
  bars: readonly DailyBar[],
  targetPeriod: "10" | "120" | "105",
  priceDecimals = 2,
): DailyBar[] {
  const factor = targetPeriod === "10" ? 10 : targetPeriod === "120" ? 2 : 26;
  return aggregateKlineBars(bars, factor, priceDecimals);
}

export function computeInitialLogicalRange(
  totalBars: number,
  visibleBars = INITIAL_VISIBLE_BARS,
): LogicalRange | null {
  if (totalBars <= 0) {
    return null;
  }
  const span = Math.max(1, Math.min(totalBars, visibleBars));
  return {
    from: Math.max(0, totalBars - span),
    to: totalBars - 1 + RIGHT_LOGICAL_GAP,
  };
}

export function computeNextLogicalRangeAfterPrepend(
  previousRange: LogicalRange | null,
  prependedCount: number,
  totalBars: number,
  origin: "drag" | "button",
): LogicalRange | null {
  if (totalBars <= 0) {
    return null;
  }
  if (!previousRange) {
    return computeInitialLogicalRange(totalBars);
  }
  if (prependedCount <= 0) {
    return previousRange;
  }

  const span = Math.max(15, previousRange.to - previousRange.from);
  if (origin === "drag") {
    return {
      from: previousRange.from + prependedCount,
      to: previousRange.to + prependedCount,
    };
  }

  const reveal = Math.min(prependedCount, Math.max(12, Math.floor(span * 0.38)));
  const nextFrom = Math.max(0, prependedCount - reveal);
  const maxTo = totalBars - 1 + RIGHT_LOGICAL_GAP;
  return {
    from: nextFrom,
    to: Math.min(maxTo, nextFrom + span),
  };
}

/**
 * Encodes a bar key into a Lightweight Charts `Time` value:
 * - Daily+: ISO string `"YYYY-MM-DD"`
 * - Minute: UTC wall-clock Unix seconds (`Date.UTC(y, m-1, d, hh, mm) / 1000`)
 *   so exchange wall-clock times render identically regardless of OS timezone.
 */
export function barKeyToChartTime(key: string): ChartTimeValue | null {
  if (ISO_DATE_PATTERN.test(key)) {
    return key;
  }
  const m = key.match(/^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/);
  if (!m) {
    return null;
  }
  const ms = Date.UTC(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    Number(m[4]),
    Number(m[5]),
    0,
  );
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : null;
}

/** Decodes a Lightweight Charts `Time` value back to our canonical bar key. */
export function chartTimeToBarKey(
  time: unknown,
  isMinute = false,
): string | null {
  if (time === null || time === undefined) return null;
  if (typeof time === "string") {
    return time;
  }
  if (typeof time === "number" && Number.isFinite(time)) {
    const d = new Date(time * 1000);
    const y = String(d.getUTCFullYear()).padStart(4, "0");
    const mo = String(d.getUTCMonth() + 1).padStart(2, "0");
    const day = String(d.getUTCDate()).padStart(2, "0");
    if (!isMinute) {
      return `${y}-${mo}-${day}`;
    }
    const hh = String(d.getUTCHours()).padStart(2, "0");
    const mm = String(d.getUTCMinutes()).padStart(2, "0");
    return `${y}-${mo}-${day} ${hh}:${mm}`;
  }
  if (
    typeof time === "object" &&
    "year" in time &&
    "month" in time &&
    "day" in time
  ) {
    const bd = time as { year: number; month: number; day: number };
    const y = String(bd.year).padStart(4, "0");
    const m = String(bd.month).padStart(2, "0");
    const d = String(bd.day).padStart(2, "0");
    return `${y}-${m}-${d}`;
  }
  return null;
}

export function formatUtcChartTimestamp(
  unixSeconds: number,
  mode: "year" | "month" | "day" | "time" | "full",
): string {
  const d = new Date(unixSeconds * 1000);
  const y = String(d.getUTCFullYear()).padStart(4, "0");
  const mo = String(d.getUTCMonth() + 1).padStart(2, "0");
  const day = String(d.getUTCDate()).padStart(2, "0");
  const hh = String(d.getUTCHours()).padStart(2, "0");
  const mm = String(d.getUTCMinutes()).padStart(2, "0");
  switch (mode) {
    case "year":
      return y;
    case "month":
      return `${y}-${mo}`;
    case "day":
      return `${mo}-${day}`;
    case "time":
      return `${mo}-${day} ${hh}:${mm}`;
    case "full":
      return `${y}-${mo}-${day} ${hh}:${mm}`;
  }
}

export function toChartSeriesData(
  bars: readonly DailyBar[],
): {
  candles: CandlePoint[];
  volumes: VolumePoint[];
  barByDate: Map<string, DailyBar>;
} {
  const candles: CandlePoint[] = [];
  const volumes: VolumePoint[] = [];
  const barByDate = new Map<string, DailyBar>();

  for (const bar of bars) {
    if (!isValidDailyBar(bar)) {
      continue;
    }
    const time = barKeyToChartTime(bar.tradingDate);
    if (time === null) {
      continue;
    }
    barByDate.set(bar.tradingDate, bar);
    candles.push({
      time,
      open: bar.open,
      high: bar.high,
      low: bar.low,
      close: bar.close,
    });
    const isUp = bar.close >= bar.open;
    volumes.push({
      time,
      value: Math.max(0, bar.volume),
      color: isUp ? UP_VOLUME_COLOR : DOWN_VOLUME_COLOR,
    });
  }

  return { candles, volumes, barByDate };
}

export function previousCalendarDate(isoDate: string): string | null {
  if (!ISO_DATE_PATTERN.test(isoDate)) {
    return null;
  }
  const [year, month, day] = isoDate.split("-").map(Number);
  const utc = new Date(Date.UTC(year, month - 1, day));
  if (
    utc.getUTCFullYear() !== year ||
    utc.getUTCMonth() !== month - 1 ||
    utc.getUTCDate() !== day
  ) {
    return null;
  }
  utc.setUTCDate(utc.getUTCDate() - 1);
  const y = String(utc.getUTCFullYear()).padStart(4, "0");
  const m = String(utc.getUTCMonth() + 1).padStart(2, "0");
  const d = String(utc.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

/**
 * Computes the minute-bar backward cursor (`oldest - 1 minute`) formatted as `YYYYMMDDHHmmss`.
 */
export function previousMinuteCursor(barTimestamp: string): string | null {
  const m = barTimestamp.match(/^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/);
  if (!m) {
    return null;
  }
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const hour = Number(m[4]);
  const minute = Number(m[5]);
  const utc = new Date(Date.UTC(year, month - 1, day, hour, minute, 0));
  if (
    utc.getUTCFullYear() !== year ||
    utc.getUTCMonth() !== month - 1 ||
    utc.getUTCDate() !== day ||
    utc.getUTCHours() !== hour ||
    utc.getUTCMinutes() !== minute
  ) {
    return null;
  }
  utc.setUTCMinutes(utc.getUTCMinutes() - 1);
  const y = String(utc.getUTCFullYear()).padStart(4, "0");
  const mo = String(utc.getUTCMonth() + 1).padStart(2, "0");
  const d = String(utc.getUTCDate()).padStart(2, "0");
  const hh = String(utc.getUTCHours()).padStart(2, "0");
  const mm = String(utc.getUTCMinutes()).padStart(2, "0");
  return `${y}${mo}${d}${hh}${mm}00`;
}

export function computeNextBeforeCursor(
  oldestBarTime: string,
  period: string,
): string | null {
  return isMinutePeriod(period)
    ? previousMinuteCursor(oldestBarTime)
    : previousCalendarDate(oldestBarTime);
}

export function formatAdjustLabel(adjust: Adjust): string {
  switch (adjust) {
    case "qfq":
      return "前复权";
    case "hfq":
      return "后复权";
    case "none":
      return "不复权";
  }
}

export function formatPeriodLabel(period: string): string {
  switch (period) {
    case "1":
      return "1分";
    case "5":
      return "5分";
    case "10":
      return "10分";
    case "15":
      return "15分";
    case "30":
      return "30分";
    case "60":
      return "60分";
    case "120":
      return "120分";
    case "101":
      return "日 K";
    case "102":
      return "周 K";
    case "103":
      return "月 K";
    case "104":
      return "季 K";
    case "105":
      return "半年 K";
    case "106":
      return "年 K";
    default:
      return period;
  }
}

export function directionClass(
  value: number | null | undefined,
): "up" | "down" | "flat" {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "flat";
  }
  if (value > 1e-9) return "up";
  if (value < -1e-9) return "down";
  return "flat";
}

export function formatPrice(
  value: number | null | undefined,
  decimals = 2,
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  if (decimals === 3) {
    return priceFormatter3.format(value);
  }
  if (decimals === 2) {
    return priceFormatter.format(value);
  }
  return new Intl.NumberFormat("zh-CN", {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  }).format(value);
}

export function formatSignedPrice(
  value: number | null | undefined,
  decimals = 2,
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  if (Math.abs(value) < 1e-9) {
    return (0).toFixed(decimals);
  }
  return `${value > 0 ? "+" : ""}${value.toFixed(decimals)}`;
}

export function formatSignedPercent(
  value: number | null | undefined,
  digits = 2,
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  if (Math.abs(value) < 1e-9) {
    return `${(0).toFixed(digits)}%`;
  }
  return `${value > 0 ? "+" : ""}${value.toFixed(digits)}%`;
}

export function formatVolumeShares(value: number | null | undefined): string {
  return formatVolumeWithUnit(value, "股");
}

export function formatVolumeWithUnit(
  value: number | null | undefined,
  unit = "股",
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const abs = Math.abs(value);
  if (abs >= 1e8) {
    return `${(value / 1e8).toFixed(2)}亿${unit}`;
  }
  if (abs >= 1e4) {
    return `${(value / 1e4).toFixed(2)}万${unit}`;
  }
  return `${integerFormatter.format(value)}${unit}`;
}

export function formatVolumeAxis(value: number): string {
  if (!Number.isFinite(value)) {
    return "";
  }
  const abs = Math.abs(value);
  if (abs >= 1e8) {
    return `${(value / 1e8).toFixed(2)}亿`;
  }
  if (abs >= 1e4) {
    return `${(value / 1e4).toFixed(0)}万`;
  }
  return String(Math.round(value));
}

export function formatAmountYuan(value: number | null | undefined): string {
  return formatAmountWithCurrency(value, "CNY");
}

export function formatAmountWithCurrency(
  value: number | null | undefined,
  currency = "CNY",
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const suffix =
    currency === "HKD" ? "HK$" : currency === "USD" ? "USD" : "元";
  const abs = Math.abs(value);
  if (abs >= 1e8) {
    return `${(value / 1e8).toFixed(2)}亿${currency === "CNY" || currency === "" ? "" : ` ${suffix}`}`;
  }
  if (abs >= 1e4) {
    return `${(value / 1e4).toFixed(2)}万${currency === "CNY" || currency === "" ? "" : ` ${suffix}`}`;
  }
  return `${value.toFixed(2)}${currency === "" ? "" : suffix}`;
}
