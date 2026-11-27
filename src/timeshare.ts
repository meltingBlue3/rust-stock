import type {
  NetInflowPoint,
  TickBundle,
  TickCacheMeta,
  TickRow,
  TickTierFilter,
  TimeshareBundle,
  TimeshareMode,
  TimesharePoint,
} from "./types.ts";

export const DEFAULT_TICK_PAGE_SIZE = 50;

export const TIMESHARE_MODE_OPTIONS: ReadonlyArray<{
  value: TimeshareMode;
  label: string;
  days: number;
}> = [
  { value: "today", label: "当日", days: 1 },
  { value: "multi3", label: "3日", days: 3 },
  { value: "multi5", label: "5日", days: 5 },
  { value: "history", label: "历史日期", days: 1 },
];

export const TICK_TIER_OPTIONS: ReadonlyArray<{
  value: TickTierFilter;
  label: string;
  shortLabel: string;
  color: string;
}> = [
  { value: 0, label: "全部档位", shortLabel: "全部", color: "#475569" },
  { value: 1, label: "超大单 (≥100万)", shortLabel: "超大单", color: "#dc2626" },
  { value: 2, label: "大单 (20-100万)", shortLabel: "大单", color: "#d97706" },
  { value: 3, label: "中单 (4-20万)", shortLabel: "中单", color: "#2563eb" },
  { value: 4, label: "小单 (<4万)", shortLabel: "小单", color: "#059669" },
];

export type TimeshareViewState = {
  mode: TimeshareMode;
  tradeDate: string;
  bundle: TimeshareBundle | null;
  loadingTimeshare: boolean;
  timeshareError: string;
  ticks: TickBundle | null;
  loadingTicks: boolean;
  ticksError: string;
  tierFilter: TickTierFilter;
  tickPage: number;
  tickPageSize: number;
  tickPaneOpen: boolean;
  autoRefresh: boolean;
  lastUpdatedAt: string | null;
};

export function createEmptyTimeshareState(): TimeshareViewState {
  return {
    mode: "today",
    tradeDate: "",
    bundle: null,
    loadingTimeshare: false,
    timeshareError: "",
    ticks: null,
    loadingTicks: false,
    ticksError: "",
    tierFilter: 0,
    tickPage: 1,
    tickPageSize: DEFAULT_TICK_PAGE_SIZE,
    tickPaneOpen: true,
    autoRefresh: true,
    lastUpdatedAt: null,
  };
}

export function resetTimeshareForStockSwitch(
  prev: TimeshareViewState,
): TimeshareViewState {
  return {
    ...prev,
    mode: "today",
    tradeDate: "",
    bundle: null,
    loadingTimeshare: false,
    timeshareError: "",
    ticks: null,
    loadingTicks: false,
    ticksError: "",
    tierFilter: 0,
    tickPage: 1,
    lastUpdatedAt: null,
  };
}

export function daysForTimeshareMode(mode: TimeshareMode): number {
  switch (mode) {
    case "multi3":
      return 3;
    case "multi5":
      return 5;
    default:
      return 1;
  }
}

export function beginTimeshareRequest(
  prev: TimeshareViewState,
  mode: TimeshareMode,
  tradeDate: string,
  preserveExisting: boolean,
): TimeshareViewState {
  return {
    ...prev,
    mode,
    tradeDate,
    loadingTimeshare: true,
    timeshareError: preserveExisting ? prev.timeshareError : "",
    bundle: preserveExisting ? prev.bundle : null,
    lastUpdatedAt: preserveExisting ? prev.lastUpdatedAt : null,
  };
}

export function mergeIntradayTimesharePoints(
  existing: readonly TimesharePoint[],
  incoming: readonly TimesharePoint[],
  preClose: number,
  priceDecimals: number,
): TimesharePoint[] {
  const byKey = new Map<string, TimesharePoint>();
  for (const pt of existing) {
    byKey.set(`${pt.date} ${pt.time}`, pt);
  }
  for (const pt of incoming) {
    byKey.set(`${pt.date} ${pt.time}`, pt);
  }
  const scale = 10 ** priceDecimals;
  return Array.from(byKey.entries())
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([, pt]) =>
      preClose > 0
        ? {
            ...pt,
            change: Math.round((pt.price - preClose) * scale) / scale,
            changePercent:
              Math.round(((pt.price - preClose) / preClose) * 10000) / 100,
          }
        : pt,
    );
}

export function applyTimeshareSuccess(
  prev: TimeshareViewState,
  incoming: TimeshareBundle,
  updatedAt: string,
  incremental: boolean,
): TimeshareViewState {
  let finalBundle = incoming;
  if (
    incremental &&
    prev.bundle &&
    !incoming.isMultiDay &&
    !prev.bundle.isMultiDay &&
    prev.bundle.instrumentKey === incoming.instrumentKey &&
    incoming.tradeDates.length === 1 &&
    prev.bundle.tradeDates[0] === incoming.tradeDates[0] &&
    prev.bundle.source === incoming.source &&
    prev.bundle.timezone === incoming.timezone &&
    prev.bundle.currency === incoming.currency &&
    prev.bundle.volumeUnit === incoming.volumeUnit &&
    prev.bundle.priceDecimals === incoming.priceDecimals &&
    prev.bundle.points.length > 0 &&
    incoming.points.length > 0
  ) {
    const preClose = incoming.preClose > 0 ? incoming.preClose : prev.bundle.preClose;
    const mergedPoints = mergeIntradayTimesharePoints(
      prev.bundle.points,
      incoming.points,
      preClose,
      incoming.priceDecimals,
    );
    const last = mergedPoints[mergedPoints.length - 1];
    let high = mergedPoints[0].price;
    let low = mergedPoints[0].price;
    let totalVolume = 0;
    let totalAmount = 0;
    for (const pt of mergedPoints) {
      if (pt.price > high) high = pt.price;
      if (pt.price < low) low = pt.price;
      totalVolume += pt.volume;
      totalAmount += pt.amount;
    }
    finalBundle = {
      ...incoming,
      preClose,
      points: mergedPoints,
      days:
        incoming.days.length > 0
          ? [{ ...incoming.days[0], preClose, points: mergedPoints }]
          : incoming.days,
      summary: {
        ...incoming.summary,
        preClose,
        open: mergedPoints[0]?.price ?? incoming.summary.open,
        high,
        low,
        close: last?.price ?? incoming.summary.close,
        avgPrice: last?.avg ?? incoming.summary.avgPrice,
        totalVolume,
        totalAmount: Math.round(totalAmount * 100) / 100,
        change: last?.change ?? incoming.summary.change,
        changePercent: last?.changePercent ?? incoming.summary.changePercent,
      },
    };
  }

  const keepTicks =
    prev.bundle?.instrumentKey === incoming.instrumentKey &&
    prev.bundle.tradeDates.length === incoming.tradeDates.length &&
    prev.bundle.tradeDates.every((date, index) => date === incoming.tradeDates[index]);

  return {
    ...prev,
    bundle: finalBundle,
    ticks: keepTicks ? prev.ticks : null,
    ticksError: keepTicks ? prev.ticksError : "",
    tickPage: keepTicks ? prev.tickPage : 1,
    loadingTimeshare: false,
    timeshareError: "",
    lastUpdatedAt: updatedAt,
  };
}

export function applyTimeshareFailure(
  prev: TimeshareViewState,
  error: string,
): TimeshareViewState {
  return {
    ...prev,
    loadingTimeshare: false,
    timeshareError: error,
  };
}

export function beginTicksRequest(
  prev: TimeshareViewState,
  preserveExisting: boolean,
): TimeshareViewState {
  return {
    ...prev,
    loadingTicks: true,
    ticksError: preserveExisting ? prev.ticksError : "",
    ticks: preserveExisting ? prev.ticks : null,
    tickPage: preserveExisting ? prev.tickPage : 1,
  };
}

export function applyTicksSuccess(
  prev: TimeshareViewState,
  ticks: TickBundle,
): TimeshareViewState {
  return {
    ...prev,
    ticks,
    loadingTicks: false,
    ticksError: "",
  };
}

export function applyTicksFailure(
  prev: TimeshareViewState,
  error: string,
): TimeshareViewState {
  return {
    ...prev,
    loadingTicks: false,
    ticksError: error,
  };
}

export type PaginatedTicksResult = {
  rows: TickRow[];
  totalFiltered: number;
  totalPages: number;
  safePage: number;
};

/**
 * Filters strictly ascending canonical `ticks` by amount tier (`0 = all`, `1..4 = tier`),
 * reverses into newest-first display order for the UI table, and returns the requested page.
 */
export function filterAndPaginateTicks(
  ticks: readonly TickRow[],
  tierFilter: TickTierFilter,
  page: number,
  pageSize = DEFAULT_TICK_PAGE_SIZE,
): PaginatedTicksResult {
  const safeSize = Math.max(1, pageSize);
  const filteredDesc: TickRow[] = [];
  for (let i = ticks.length - 1; i >= 0; i -= 1) {
    const row = ticks[i];
    if (tierFilter === 0 || row.tier === tierFilter) {
      filteredDesc.push(row);
    }
  }
  const totalFiltered = filteredDesc.length;
  const totalPages = Math.max(1, Math.ceil(totalFiltered / safeSize));
  const safePage = Math.max(1, Math.min(page, totalPages));
  const start = (safePage - 1) * safeSize;
  const rows = filteredDesc.slice(start, start + safeSize);
  return { rows, totalFiltered, totalPages, safePage };
}

export type PriceBounds = {
  minPrice: number;
  maxPrice: number;
  maxPct: number;
  preClose: number;
};

/**
 * Computes symmetric price bounds centered on `preClose` so the dashed baseline sits cleanly
 * in the vertical center of the timeshare chart (standard CN/HK/US terminal convention).
 */
export function computeTimesharePriceBounds(
  points: readonly TimesharePoint[],
  preClose: number,
): PriceBounds {
  const base =
    preClose > 0
      ? preClose
      : points.length > 0 && points[0].price > 0
        ? points[0].price
        : 100;
  let maxDev = 0;
  for (const pt of points) {
    if (pt.price > 0) {
      maxDev = Math.max(maxDev, Math.abs(pt.price - base));
    }
    if (pt.avg > 0) {
      maxDev = Math.max(maxDev, Math.abs(pt.avg - base));
    }
  }
  // Keep at least a 0.5% symmetric envelope so flat open or zero-movement periods remain legible.
  const minDev = base * 0.005;
  const padded = Math.max(maxDev * 1.12, minDev);
  const maxPct = (padded / base) * 100;
  return {
    minPrice: base - padded,
    maxPrice: base + padded,
    maxPct,
    preClose: base,
  };
}

export type TimeshareDivider = {
  slotIndex: number;
  kind: "lunch" | "day";
  label: string;
};

/**
 * Finds intra-day lunch break dividers (CN `11:30/13:00`, HK `12:00/13:00`) and multi-day
 * date boundary dividers along the plotted point array.
 */
export function findTimeshareDividers(
  bundle: TimeshareBundle,
): TimeshareDivider[] {
  const pts = bundle.points;
  const dividers: TimeshareDivider[] = [];
  if (pts.length === 0) return dividers;

  const isCnLike =
    bundle.market === "SH" ||
    bundle.market === "SZ" ||
    bundle.market === "BJ" ||
    bundle.market === "CSI";
  const isHkLike =
    bundle.market === "HK" ||
    (bundle.market === "GLOBAL" && bundle.timezone === "Asia/Hong_Kong");

  for (let i = 1; i < pts.length; i += 1) {
    const prev = pts[i - 1];
    const cur = pts[i];
    if (cur.date !== prev.date) {
      dividers.push({
        slotIndex: i,
        kind: "day",
        label: cur.date.slice(5),
      });
      continue;
    }
    if (isCnLike && prev.time <= "11:30" && cur.time >= "13:00") {
      dividers.push({
        slotIndex: i,
        kind: "lunch",
        label: "11:30/13:00",
      });
    } else if (isHkLike && prev.time <= "12:00" && cur.time >= "13:00") {
      dividers.push({
        slotIndex: i,
        kind: "lunch",
        label: "12:00/13:00",
      });
    }
  }
  return dividers;
}

/**
 * Aligns minute-bucketed cumulative net inflow points onto the exact timeshare point slots
 * (forward-filling the latest cumulative net inflow so both charts share identical X coordinates).
 */
export function alignNetInflowToTimeshare(
  points: readonly TimesharePoint[],
  inflowSeries: readonly NetInflowPoint[],
): Array<NetInflowPoint | null> {
  if (points.length === 0 || inflowSeries.length === 0) {
    return points.map(() => null);
  }
  const aligned: Array<NetInflowPoint | null> = [];
  let cursor = 0;
  let lastSeen: NetInflowPoint | null = null;
  for (const pt of points) {
    while (cursor < inflowSeries.length) {
      const candidate = inflowSeries[cursor];
      if (
        candidate.date > pt.date ||
        (candidate.date === pt.date && candidate.time > pt.time)
      ) {
        break;
      }
      lastSeen = candidate;
      cursor += 1;
    }
    aligned.push(lastSeen?.date === pt.date ? lastSeen : null);
  }
  return aligned;
}

export function formatSignedCompactMoney(
  value: number,
  currency = "CNY",
): string {
  const sign = value > 0 ? "+" : value < 0 ? "-" : "";
  const abs = Math.abs(value);
  const symbol =
    currency === "USD" ? "$" : currency === "HKD" ? "HK$" : currency === "CNY" ? "¥" : "";
  if (abs >= 1e8) {
    return `${sign}${symbol}${(abs / 1e8).toFixed(2)}亿`;
  }
  if (abs >= 1e4) {
    return `${sign}${symbol}${(abs / 1e4).toFixed(1)}万`;
  }
  return `${sign}${symbol}${abs.toFixed(0)}`;
}

export function formatCompactMoney(value: number, currency = "CNY"): string {
  const abs = Math.abs(value);
  const symbol =
    currency === "USD" ? "$" : currency === "HKD" ? "HK$" : currency === "CNY" ? "¥" : "";
  if (abs >= 1e8) {
    return `${symbol}${(abs / 1e8).toFixed(2)}亿`;
  }
  if (abs >= 1e4) {
    return `${symbol}${(abs / 1e4).toFixed(1)}万`;
  }
  return `${symbol}${abs.toFixed(0)}`;
}

export function formatCacheStatusBadge(
  meta: TickCacheMeta | null | undefined,
): { text: string; variant: "hit" | "live" | "idle" } {
  if (!meta || meta.rowCount === 0) {
    return { text: "暂无分笔", variant: "idle" };
  }
  if (meta.hit) {
    const mins = Math.max(1, Math.ceil(meta.expiresInSeconds / 60));
    return { text: `缓存命中 · 5m TTL (${mins}m)`, variant: "hit" };
  }
  if (meta.skipped) {
    return { text: "强刷直取", variant: "live" };
  }
  return { text: "实时直取", variant: "live" };
}

export function defaultHistoryTradeDate(): string {
  const d = new Date();
  d.setDate(d.getDate() - 1);
  while (d.getDay() === 0 || d.getDay() === 6) {
    d.setDate(d.getDate() - 1);
  }
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}
