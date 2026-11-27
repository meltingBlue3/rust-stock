import type { Adjust, DailyBar, DailyKLinePage } from "./types.ts";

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

export type CandlePoint = {
  time: string;
  open: number;
  high: number;
  low: number;
  close: number;
};

export type VolumePoint = {
  time: string;
  value: number;
  color: string;
};

export type KlineUpdateMeta = {
  seq: number;
  kind: "initial" | "prepend";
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
  period: string;
  source: string;
  pinnedSource: string | null;
  sourceLabel: string;
  host: string | null;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  oldestTradingDate: string | null;
  latestTradingDate: string | null;
  nextBeforeDate: string | null;
  hasMore: boolean;
};

export type KlineViewState = {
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
      reason: "code" | "period" | "source" | "actualAdjust";
      message: string;
      reloadSource?: string;
      reloadSourceLabel?: string;
    };

const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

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

function isValidDailyBar(bar: DailyBar): boolean {
  return (
    ISO_DATE_PATTERN.test(bar.tradingDate) &&
    Number.isFinite(bar.open) &&
    Number.isFinite(bar.high) &&
    Number.isFinite(bar.low) &&
    Number.isFinite(bar.close) &&
    Number.isFinite(bar.volume)
  );
}

export function createEmptyKlineState(adjust: Adjust = "qfq"): KlineViewState {
  return {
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
): KlineViewState {
  return {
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
): KlineViewState {
  return {
    ...prev,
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
            text: `正在加载${formatAdjustLabel(adjust)}日 K…`,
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
  return {
    requestedAdjust: page.requestedAdjust,
    bars: merged.bars,
    loaded: {
      code: page.code,
      period: page.period,
      source: page.source,
      pinnedSource: pinnedSource ?? null,
      sourceLabel: page.sourceLabel,
      host: page.host,
      requestedAdjust: page.requestedAdjust,
      actualAdjust: page.actualAdjust,
      oldestTradingDate: merged.oldestTradingDate ?? page.oldestTradingDate,
      latestTradingDate: merged.latestTradingDate ?? page.latestTradingDate,
      nextBeforeDate: hasMore ? page.nextBeforeDate : null,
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
            text: `已加载全部 ${merged.bars.length} 根日 K`,
          }
        : { type: "idle", text: "" },
  };
}

/**
 * On initial/switch failure: preserves existing `bars` and `loaded` ONLY when
 * refreshing the exact same instrument code AND loaded adjust口径; otherwise clears
 * both `bars` and `loaded` so stale stock/adjust/source/as-of metadata is never shown.
 */
export function applyInitialKlineFailure(
  prev: KlineViewState,
  adjust: Adjust,
  errorMessage: string,
  targetCode?: string,
): KlineViewState {
  const sameInstrument =
    targetCode === undefined ||
    (prev.loaded !== null &&
      prev.loaded.code.toUpperCase() === targetCode.trim().toUpperCase());
  const canKeepExisting =
    sameInstrument &&
    prev.bars.length > 0 &&
    prev.loaded !== null &&
    prev.loaded.requestedAdjust === adjust &&
    prev.loaded.actualAdjust === adjust;

  return {
    ...prev,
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
 * Only allows appending an earlier history page when instrument code, period,
 * actual data source, and actual adjust all match the currently loaded series.
 */
export function checkPageAppendCompatibility(
  loaded: Pick<
    LoadedSeriesMeta,
    "code" | "period" | "source" | "sourceLabel" | "actualAdjust"
  >,
  incoming: Pick<
    DailyKLinePage,
    "code" | "period" | "source" | "sourceLabel" | "actualAdjust"
  >,
): PageAppendCompatibility {
  if (loaded.code !== incoming.code) {
    return {
      compatible: false,
      reason: "code",
      message: `分页返回的标的（${incoming.code}）与当前图表（${loaded.code}）不一致，已阻止合并。`,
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
  // An exhausted page has no bars to mix, but must still identify this instrument and period.
  if (
    !compat.compatible &&
    (!exhausted || compat.reason === "code" || compat.reason === "period")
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
        host: compat.compatible ? page.host ?? prev.loaded.host : prev.loaded.host,
        nextBeforeDate: null,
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
    ? (page.nextBeforeDate ??
      (merged.oldestTradingDate
        ? previousCalendarDate(merged.oldestTradingDate)
        : null))
    : null;
  const stillHasMore = page.hasMore && nextCursor !== null;

  return {
    ...prev,
    bars: merged.bars,
    loaded: {
      ...prev.loaded,
      host: page.host ?? prev.loaded.host,
      oldestTradingDate: merged.oldestTradingDate,
      latestTradingDate: merged.latestTradingDate,
      nextBeforeDate: nextCursor,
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

/**
 * Merges incoming K-line bars into the loaded history in strict ascending
 * `tradingDate` order without duplicate dates.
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

export function toChartSeriesData(bars: readonly DailyBar[]): {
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
    barByDate.set(bar.tradingDate, bar);
    candles.push({
      time: bar.tradingDate,
      open: bar.open,
      high: bar.high,
      low: bar.low,
      close: bar.close,
    });
    const isUp = bar.close >= bar.open;
    volumes.push({
      time: bar.tradingDate,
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
    case "101":
      return "日 K";
    case "102":
      return "周 K";
    case "103":
      return "月 K";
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
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const abs = Math.abs(value);
  if (abs >= 1e8) {
    return `${(value / 1e8).toFixed(2)}亿股`;
  }
  if (abs >= 1e4) {
    return `${(value / 1e4).toFixed(2)}万股`;
  }
  return `${integerFormatter.format(value)}股`;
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
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const abs = Math.abs(value);
  if (abs >= 1e8) {
    return `${(value / 1e8).toFixed(2)}亿`;
  }
  if (abs >= 1e4) {
    return `${(value / 1e4).toFixed(2)}万`;
  }
  return `${value.toFixed(2)}元`;
}
