import type { Adjust, DailyBar } from "./types.ts";

export const UP_COLOR = "#dc2e3c";
export const DOWN_COLOR = "#0c9463";
export const UP_VOLUME_COLOR = "rgba(220, 46, 60, 0.52)";
export const DOWN_VOLUME_COLOR = "rgba(12, 148, 99, 0.52)";

export const DEFAULT_INITIAL_LIMIT = 800;
export const DEFAULT_PAGE_LIMIT = 400;
export const INITIAL_VISIBLE_BARS = 90;
export const RIGHT_LOGICAL_GAP = 3;
export const LEFT_EDGE_TRIGGER_BARS = 15;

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

const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

const priceFormatter = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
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

export function formatPrice(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  return priceFormatter.format(value);
}

export function formatSignedPrice(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  if (Math.abs(value) < 1e-9) {
    return "0.00";
  }
  return `${value > 0 ? "+" : ""}${value.toFixed(2)}`;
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
