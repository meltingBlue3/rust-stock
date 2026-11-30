import { useEffect, useMemo, useRef, useState } from "react";

import {
  DOWN_COLOR,
  EXTRA_AGGREGATED_PERIOD_OPTIONS,
  PRIMARY_PERIOD_OPTIONS,
  UP_COLOR,
  directionClass,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatVolumeWithUnit,
} from "../kline.ts";
import { formatProvenanceTimezoneShort } from "../quotes.ts";
import {
  TICK_TIER_OPTIONS,
  TIMESHARE_MODE_OPTIONS,
  alignNetInflowToTimeshare,
  computeTimesharePriceBounds,
  defaultHistoryTradeDate,
  filterAndPaginateTicks,
  findTimeshareDividers,
  formatCacheStatusBadge,
  formatCompactMoney,
  formatSignedCompactMoney,
  type TimeshareViewState,
} from "../timeshare.ts";
import type {
  PeriodCode,
  TickTierFilter,
  TimeshareMode,
} from "../types.ts";

const MINUTE_OPTIONS = PRIMARY_PERIOD_OPTIONS.filter(
  (opt) => opt.group === "minute",
);
const DAILY_OPTIONS = PRIMARY_PERIOD_OPTIONS.filter(
  (opt) => opt.group === "daily",
);

const TIER_COLORS: Record<number, string> = {
  1: "#dc2626",
  2: "#d97706",
  3: "#2563eb",
  4: "#059669",
};

const qtyFormat = new Intl.NumberFormat("zh-CN");

export type TimesharePanelProps = {
  code: string;
  currency?: string;
  priceDecimals?: number;
  quickIndexReturnLabel?: string | null;
  state: TimeshareViewState;
  activeAlertCount: number;
  hasTriggeredAlert: boolean;
  onSelectKlinePeriod: (period: PeriodCode) => void;
  onSwitchToAuction?: () => void;
  onModeChange: (mode: TimeshareMode, tradeDate?: string) => void;
  onForceRefresh: () => void;
  onRefresh: () => void;
  onToggleAutoRefresh: () => void;
  onToggleTickPane: () => void;
  onTierFilterChange: (tier: TickTierFilter) => void;
  onTickPageChange: (page: number) => void;
  onOpenAlerts: () => void;
  onExitQuickIndex?: () => void;
};

export function TimesharePanel({
  code,
  currency = "CNY",
  priceDecimals = 2,
  quickIndexReturnLabel = null,
  state,
  activeAlertCount,
  hasTriggeredAlert,
  onSelectKlinePeriod,
  onSwitchToAuction,
  onModeChange,
  onForceRefresh,
  onRefresh,
  onToggleAutoRefresh,
  onToggleTickPane,
  onTierFilterChange,
  onTickPageChange,
  onOpenAlerts,
  onExitQuickIndex,
}: TimesharePanelProps) {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [stageSize, setStageSize] = useState({ width: 0, height: 0 });
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);

  const bundle = state.bundle;
  const ticks = state.ticks;
  const effectiveDecimals = Math.max(
    priceDecimals,
    bundle?.priceDecimals ?? 2,
  );
  const effectiveCurrency = bundle?.currency || currency;
  const volumeUnit = bundle?.volumeUnit ?? "";
  const points = bundle?.points ?? [];
  const hasPoints = points.length > 0;

  const coverageWarning = ticks?.coverageWarning;
  const chartStale = hasPoints && Boolean(state.timeshareError);
  const ticksStale = Boolean(ticks?.totalTicks && state.ticksError);
  const inflowSeries = ticks?.netInflowSeries;
  const alignedInflow = useMemo(
    () => (inflowSeries?.length ? alignNetInflowToTimeshare(points, inflowSeries) : []),
    [points, inflowSeries],
  );
  const hasInflowSeries = alignedInflow.some(Boolean);

  const dividers = useMemo(
    () => (bundle ? findTimeshareDividers(bundle) : []),
    [bundle],
  );

  const priceBounds = useMemo(
    () =>
      bundle
        ? computeTimesharePriceBounds(bundle.points, bundle.preClose)
        : null,
    [bundle],
  );

  const totalSlots = useMemo(() => {
    if (!bundle) return 240;
    if (bundle.isMultiDay) {
      return Math.max(bundle.points.length, 2);
    }
    return Math.max(bundle.sessionSlots || 240, bundle.points.length, 2);
  }, [bundle]);

  const paginatedTicks = useMemo(
    () =>
      filterAndPaginateTicks(
        ticks?.ticks ?? [],
        state.tierFilter,
        state.tickPage,
        state.tickPageSize,
      ),
    [ticks, state.tierFilter, state.tickPage, state.tickPageSize],
  );

  const cacheBadge = formatCacheStatusBadge(ticks?.cacheMeta);
  const ticksUpdatedAt =
    ticksStale && ticks
      ? new Date(ticks.cacheMeta.fetchedAt * 1000).toLocaleTimeString("zh-CN", {
          hour12: false,
        })
      : null;

  // Observe canvas stage container dimensions (handles window resize and tick-pane toggle).
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      setStageSize((prev) =>
        prev.width === Math.floor(rect.width) &&
        prev.height === Math.floor(rect.height)
          ? prev
          : { width: Math.floor(rect.width), height: Math.floor(rect.height) },
      );
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [state.tickPaneOpen]);

  // Reset hover index when series changes.
  useEffect(() => {
    setHoverIndex(null);
  }, [bundle?.instrumentKey, bundle?.mode, bundle?.tradeDates.join(",")]);

  // High-DPI multi-pane Canvas renderer (Price+VWAP / Volume / 4-Tier Cumulative Net Inflow).
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || stageSize.width < 120 || stageSize.height < 120) return;

    const dpr = window.devicePixelRatio || 1;
    const width = stageSize.width;
    const height = stageSize.height;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, width, height);

    if (!bundle || !priceBounds || points.length === 0) return;

    const padLeft = 68;
    const padRight = 56;
    const padTop = 34;
    const padBottom = 22;
    const plotW = Math.max(40, width - padLeft - padRight);
    const availH = Math.max(80, height - padTop - padBottom);

    const gap1 = 10;
    const gap2 = hasInflowSeries ? 10 : 0;
    const priceH = Math.round(availH * (hasInflowSeries ? 0.56 : 0.72));
    const volH = Math.round(availH * (hasInflowSeries ? 0.2 : 0.28)) - gap1;
    const inflowH = hasInflowSeries
      ? Math.max(54, availH - priceH - volH - gap1 - gap2)
      : 0;

    const priceTop = padTop;
    const priceBottom = priceTop + priceH;
    const volTop = priceBottom + gap1;
    const volBottom = volTop + volH;
    const inflowTop = volBottom + gap2;
    const inflowBottom = inflowTop + inflowH;

    const xForSlot = (idx: number) =>
      padLeft + (idx / Math.max(1, totalSlots - 1)) * plotW;
    const yForPrice = (price: number) => {
      const ratio =
        (priceBounds.maxPrice - price) /
        Math.max(1e-9, priceBounds.maxPrice - priceBounds.minPrice);
      return priceTop + ratio * priceH;
    };

    const monoFont =
      '10.5px "Cascadia Mono", "Consolas", "SFMono-Regular", ui-monospace, monospace';

    // 1. Pane backgrounds & borders
    ctx.strokeStyle = "#e2e8f0";
    ctx.lineWidth = 1;
    ctx.strokeRect(padLeft + 0.5, priceTop + 0.5, plotW - 1, priceH - 1);
    ctx.strokeRect(padLeft + 0.5, volTop + 0.5, plotW - 1, volH - 1);
    if (hasInflowSeries) {
      ctx.strokeRect(padLeft + 0.5, inflowTop + 0.5, plotW - 1, inflowH - 1);
    }

    // 2. Price horizontal grid & left/right labels (5 rows: +max, +half, preClose, -half, -max)
    ctx.font = monoFont;
    ctx.textBaseline = "middle";
    for (let step = 0; step <= 4; step += 1) {
      const frac = step / 4;
      const y = Math.round(priceTop + frac * priceH) + 0.5;
      const val =
        priceBounds.maxPrice -
        frac * (priceBounds.maxPrice - priceBounds.minPrice);
      const pct = priceBounds.maxPct * (1 - 2 * frac);

      ctx.save();
      if (step === 2) {
        ctx.strokeStyle = "#94a3b8";
        ctx.setLineDash([4, 3]);
      } else {
        ctx.strokeStyle = "#f1f5f9";
      }
      ctx.beginPath();
      ctx.moveTo(padLeft, y);
      ctx.lineTo(padLeft + plotW, y);
      ctx.stroke();
      ctx.restore();

      const color =
        step < 2 ? UP_COLOR : step > 2 ? DOWN_COLOR : "#64748b";
      ctx.fillStyle = color;
      ctx.textAlign = "right";
      ctx.fillText(val.toFixed(effectiveDecimals), padLeft - 6, y);
      ctx.textAlign = "left";
      const pctText =
        step === 2
          ? "0.00%"
          : `${pct > 0 ? "+" : ""}${pct.toFixed(2)}%`;
      ctx.fillText(pctText, padLeft + plotW + 6, y);
    }

    // 3. Lunch-break & multi-day vertical dividers
    for (const div of dividers) {
      const x = Math.round(xForSlot(div.slotIndex)) + 0.5;
      ctx.save();
      ctx.strokeStyle = div.kind === "day" ? "#cbd5e1" : "#e2e8f0";
      ctx.setLineDash(div.kind === "day" ? [3, 2] : [4, 4]);
      ctx.beginPath();
      ctx.moveTo(x, priceTop);
      ctx.lineTo(x, hasInflowSeries ? inflowBottom : volBottom);
      ctx.stroke();
      ctx.restore();
    }

    // 4. Area fill under price curve + Price line + VWAP average line
    ctx.save();
    ctx.beginPath();
    for (let i = 0; i < points.length; i += 1) {
      const x = xForSlot(i);
      const y = yForPrice(points[i].price);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    const lastX = xForSlot(points.length - 1);
    ctx.lineTo(lastX, priceBottom);
    ctx.lineTo(xForSlot(0), priceBottom);
    ctx.closePath();
    const grad = ctx.createLinearGradient(0, priceTop, 0, priceBottom);
    grad.addColorStop(0, "rgba(21, 101, 192, 0.16)");
    grad.addColorStop(1, "rgba(21, 101, 192, 0.01)");
    ctx.fillStyle = grad;
    ctx.fill();
    ctx.restore();

    // VWAP average line (amber)
    ctx.save();
    ctx.strokeStyle = "#d97706";
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    for (let i = 0; i < points.length; i += 1) {
      const x = xForSlot(i);
      const y = yForPrice(points[i].avg);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.stroke();
    ctx.restore();

    // Price line (deep crisp blue)
    ctx.save();
    ctx.strokeStyle = "#1565c0";
    ctx.lineWidth = 1.75;
    ctx.beginPath();
    for (let i = 0; i < points.length; i += 1) {
      const x = xForSlot(i);
      const y = yForPrice(points[i].price);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.stroke();
    ctx.restore();

    // 5. Volume histogram pane
    let maxVol = 1;
    for (const pt of points) {
      if (pt.volume > maxVol) maxVol = pt.volume;
    }
    const barW = Math.max(1, Math.min(4, (plotW / totalSlots) * 0.72));
    for (let i = 0; i < points.length; i += 1) {
      const pt = points[i];
      if (pt.volume <= 0) continue;
      const prevPrice = i > 0 ? points[i - 1].price : priceBounds.preClose;
      const x = xForSlot(i) - barW / 2;
      const h = Math.max(1, (pt.volume / maxVol) * (volH - 6));
      ctx.fillStyle =
        pt.price >= prevPrice
          ? "rgba(200, 37, 52, 0.72)"
          : "rgba(7, 123, 82, 0.72)";
      ctx.fillRect(x, volBottom - h, barW, h);
    }
    ctx.fillStyle = "#64748b";
    ctx.font = monoFont;
    ctx.textAlign = "right";
    ctx.textBaseline = "top";
    const maxVolLabel =
      maxVol >= 1e6
        ? `${(maxVol / 1e4).toFixed(0)}万`
        : maxVol >= 1e4
          ? `${(maxVol / 1e4).toFixed(1)}万`
          : String(maxVol);
    ctx.fillText(maxVolLabel, padLeft - 6, volTop + 3);
    ctx.textAlign = "left";
    ctx.fillText(
      volumeUnit ? `量(${volumeUnit})` : "成交量",
      padLeft + 6,
      volTop + 3,
    );

    // 6. 4-Tier Cumulative Net Inflow Sub-Pane
    if (hasInflowSeries) {
      let maxAbs = 10_000;
      for (const item of alignedInflow) {
        if (!item) continue;
        maxAbs = Math.max(
          maxAbs,
          Math.abs(item.superNet),
          Math.abs(item.largeNet),
          Math.abs(item.mediumNet),
          Math.abs(item.smallNet),
        );
      }
      maxAbs *= 1.12;
      const zeroY = Math.round(inflowTop + inflowH / 2) + 0.5;
      const yForInflow = (val: number) =>
        inflowTop + ((maxAbs - val) / (2 * maxAbs)) * inflowH;

      ctx.save();
      ctx.strokeStyle = "#cbd5e1";
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.moveTo(padLeft, zeroY);
      ctx.lineTo(padLeft + plotW, zeroY);
      ctx.stroke();
      ctx.restore();

      const drawInflowLine = (
        getter: (p: NonNullable<(typeof alignedInflow)[number]>) => number,
        color: string,
        lineW = 1.4,
      ) => {
        ctx.save();
        ctx.strokeStyle = color;
        ctx.lineWidth = lineW;
        ctx.beginPath();
        let started = false;
        for (let i = 0; i < alignedInflow.length; i += 1) {
          const item = alignedInflow[i];
          if (!item) {
            started = false;
            continue;
          }
          const x = xForSlot(i);
          const y = yForInflow(getter(item));
          if (!started) {
            ctx.moveTo(x, y);
            started = true;
          } else {
            ctx.lineTo(x, y);
          }
        }
        ctx.stroke();
        ctx.restore();
      };

      drawInflowLine((p) => p.superNet, TIER_COLORS[1], 1.6);
      drawInflowLine((p) => p.largeNet, TIER_COLORS[2], 1.4);
      drawInflowLine((p) => p.mediumNet, TIER_COLORS[3], 1.25);
      drawInflowLine((p) => p.smallNet, TIER_COLORS[4], 1.25);

      // Left axis labels (+max, 0, -max)
      ctx.font = monoFont;
      ctx.textAlign = "right";
      ctx.textBaseline = "top";
      ctx.fillStyle = UP_COLOR;
      ctx.fillText(
        formatSignedCompactMoney(maxAbs, ""),
        padLeft - 6,
        inflowTop + 2,
      );
      ctx.textBaseline = "middle";
      ctx.fillStyle = "#64748b";
      ctx.fillText("0", padLeft - 6, zeroY);
      ctx.textBaseline = "bottom";
      ctx.fillStyle = DOWN_COLOR;
      ctx.fillText(
        formatSignedCompactMoney(-maxAbs, ""),
        padLeft - 6,
        inflowBottom - 2,
      );

      // Compact top-left legend inside inflow pane
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      let lx = padLeft + 6;
      const legendItems: Array<[string, string]> = [
        [coverageWarning ? "样本净流入" : "净流入", "#64748b"],
        ["超大单", TIER_COLORS[1]],
        ["大单", TIER_COLORS[2]],
        ["中单", TIER_COLORS[3]],
        ["小单", TIER_COLORS[4]],
      ];
      for (const [text, col] of legendItems) {
        ctx.fillStyle = col;
        ctx.fillText(text, lx, inflowTop + 3);
        lx += ctx.measureText(text).width + 8;
      }
    }

    // 7. Bottom time axis labels
    const axisY = (hasInflowSeries ? inflowBottom : volBottom) + 12;
    ctx.fillStyle = "#64748b";
    ctx.font = monoFont;
    ctx.textBaseline = "middle";
    if (bundle.isMultiDay) {
      ctx.textAlign = "left";
      ctx.fillText(points[0].date.slice(5), padLeft + 2, axisY);
      for (const div of dividers) {
        if (div.kind === "day") {
          ctx.textAlign = "center";
          ctx.fillText(div.label, xForSlot(div.slotIndex), axisY);
        }
      }
      ctx.textAlign = "right";
      ctx.fillText(
        points[points.length - 1].time,
        padLeft + plotW - 2,
        axisY,
      );
    } else {
      ctx.textAlign = "left";
      ctx.fillText(points[0].time, padLeft, axisY);
      const lunchDiv = dividers.find((d) => d.kind === "lunch");
      if (lunchDiv) {
        ctx.textAlign = "center";
        ctx.fillText(lunchDiv.label, xForSlot(lunchDiv.slotIndex), axisY);
      } else if (bundle.lunchBreakLabel) {
        ctx.textAlign = "center";
        ctx.fillText(bundle.lunchBreakLabel, padLeft + plotW / 2, axisY);
      }
      ctx.textAlign = "right";
      const endLabel =
        bundle.market === "HK" || bundle.market === "US" ? "16:00" : "15:00";
      ctx.fillText(
        points.length >= totalSlots
          ? points[points.length - 1].time
          : endLabel,
        padLeft + plotW,
        axisY,
      );
    }

    // 8. Interactive hover crosshair & highlight dot
    if (hoverIndex !== null && hoverIndex >= 0 && hoverIndex < points.length) {
      const pt = points[hoverIndex];
      const cx = Math.round(xForSlot(hoverIndex)) + 0.5;
      const cy = Math.round(yForPrice(pt.price)) + 0.5;

      ctx.save();
      ctx.strokeStyle = "#475569";
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(cx, priceTop);
      ctx.lineTo(cx, hasInflowSeries ? inflowBottom : volBottom);
      ctx.moveTo(padLeft, cy);
      ctx.lineTo(padLeft + plotW, cy);
      ctx.stroke();
      ctx.restore();

      // Highlight dot on price curve
      ctx.beginPath();
      ctx.arc(cx, cy, 3.5, 0, Math.PI * 2);
      ctx.fillStyle = "#1565c0";
      ctx.fill();
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1.5;
      ctx.stroke();

      // Time badge on bottom axis
      const badgeText = bundle.isMultiDay
        ? `${pt.date.slice(5)} ${pt.time}`
        : pt.time;
      const bw = ctx.measureText(badgeText).width + 12;
      const bx = Math.max(
        padLeft,
        Math.min(padLeft + plotW - bw, cx - bw / 2),
      );
      const by = (hasInflowSeries ? inflowBottom : volBottom) + 3;
      ctx.fillStyle = "#12243a";
      ctx.fillRect(bx, by, bw, 17);
      ctx.fillStyle = "#ffffff";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(badgeText, bx + bw / 2, by + 8.5);
    }
  }, [
    alignedInflow,
    bundle,
    coverageWarning,
    dividers,
    effectiveDecimals,
    hasInflowSeries,
    hoverIndex,
    points,
    priceBounds,
    stageSize,
    totalSlots,
    volumeUnit,
  ]);

  function handleMouseMove(event: React.MouseEvent<HTMLCanvasElement>) {
    if (!bundle || points.length === 0 || stageSize.width < 120) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const padLeft = 68;
    const padRight = 56;
    const plotW = Math.max(40, stageSize.width - padLeft - padRight);
    if (x < padLeft || x > padLeft + plotW) {
      setHoverIndex(null);
      return;
    }
    const rawSlot = Math.round(
      ((x - padLeft) / plotW) * Math.max(1, totalSlots - 1),
    );
    if (rawSlot < 0 || rawSlot >= points.length) {
      setHoverIndex(points.length - 1);
    } else {
      setHoverIndex(rawSlot);
    }
  }

  const activePoint =
    hoverIndex !== null && hoverIndex < points.length
      ? points[hoverIndex]
      : points.length > 0
        ? points[points.length - 1]
        : null;
  const activeInflow =
    hoverIndex !== null && hoverIndex < alignedInflow.length
      ? alignedInflow[hoverIndex]
      : alignedInflow.length > 0
        ? alignedInflow[alignedInflow.length - 1]
        : null;

  const isHovering = hoverIndex !== null;

  return (
    <div className="chart-panel timeshare-panel" aria-label="分时走势与分笔成交">
      {/* Row 1: Unified Period Selector (`分时` active + one-click switch back to any K-line period) */}
      <div className="chart-toolbar chart-toolbar-periods">
        <div className="chart-tb-left">
          <div className="period-seg" role="group" aria-label="图表周期">
            <button
              type="button"
              className="active"
              aria-pressed="true"
              title="当前正在查看分时走势与逐笔明细"
            >
              分时
            </button>
            {onSwitchToAuction ? <button type="button" onClick={onSwitchToAuction}>竞价</button> : null}
            <span className="period-seg-sep" aria-hidden="true" />
            {MINUTE_OPTIONS.map((opt) => (
              <button
                key={opt.code}
                type="button"
                aria-pressed="false"
                onClick={() => onSelectKlinePeriod(opt.code)}
              >
                {opt.shortLabel}
              </button>
            ))}
            <span className="period-seg-sep" aria-hidden="true" />
            {DAILY_OPTIONS.map((opt) => (
              <button
                key={opt.code}
                type="button"
                aria-pressed="false"
                onClick={() => onSelectKlinePeriod(opt.code)}
              >
                {opt.shortLabel}
              </button>
            ))}
          </div>

          <select
            className="period-extra-select"
            aria-label="更多聚合周期"
            value=""
            onChange={(event) => {
              const val = event.currentTarget.value as PeriodCode | "";
              if (val) onSelectKlinePeriod(val);
            }}
          >
            <option value="">更多周期</option>
            {EXTRA_AGGREGATED_PERIOD_OPTIONS.map((opt) => (
              <option key={opt.code} value={opt.code}>
                {opt.label}
              </option>
            ))}
          </select>

          {quickIndexReturnLabel && onExitQuickIndex ? (
            <button
              type="button"
              className="quick-return-btn"
              onClick={onExitQuickIndex}
              title={`退出快捷指数预览，返回 ${quickIndexReturnLabel}`}
            >
              ← 返回 {quickIndexReturnLabel}
            </button>
          ) : null}
        </div>

        <div className="chart-tb-right">
          {bundle ? (
            <span
              className="chart-src-pill"
              title={
                bundle.host
                  ? `分时数据源：${bundle.sourceLabel}（${bundle.source}）· ${bundle.host}`
                  : `分时数据源：${bundle.sourceLabel}（${bundle.source}）`
              }
            >
              <span className="dot" aria-hidden="true" />
              <span>{bundle.sourceLabel}</span>
            </span>
          ) : (
            <span className="chart-src-pill pending">
              <span className="dot" aria-hidden="true" />
              <span>{state.loadingTimeshare ? "连接中…" : "未加载"}</span>
            </span>
          )}

          {ticks?.supported && ticks.totalTicks > 0 && !ticksStale ? (
            <span
              className={`ts-cache-pill ${cacheBadge.variant}`}
              title={`分笔来源：${ticks.sourceLabel || "—"} · ${ticks.totalTicks} 笔`}
            >
              {cacheBadge.text}
            </span>
          ) : null}

          {activeAlertCount > 0 || hasTriggeredAlert ? (
            <button
              type="button"
              className={`chart-alert-pill ${hasTriggeredAlert ? "triggered" : ""}`}
              onClick={onOpenAlerts}
              title="查看或管理当前标的价位预警"
            >
              {hasTriggeredAlert
                ? "⚡ 预警已触发"
                : `🔔 预警 (${activeAlertCount})`}
            </button>
          ) : null}

          <button
            type="button"
            className="ts-force-btn"
            disabled={state.loadingTimeshare || state.loadingTicks}
            onClick={onForceRefresh}
            title="跳过 5 分钟 SQLite 缓存，直连上游强刷分时与分笔"
          >
            ⚡ 强刷直取
          </button>

          {state.mode === "today" ? (
            <button
              type="button"
              className={`chart-icon-btn ${state.autoRefresh ? "ts-auto-on" : ""}`}
              onClick={onToggleAutoRefresh}
              title="盘中每 10 秒增量刷新当日分时与分笔"
            >
              {state.autoRefresh ? "自动刷新: 开" : "自动刷新: 关"}
            </button>
          ) : null}

          <button
            type="button"
            className={`chart-icon-btn ${state.tickPaneOpen ? "ts-pane-on" : ""}`}
            onClick={onToggleTickPane}
            title={state.tickPaneOpen ? "收起右侧分笔明细栏" : "展开右侧分笔明细栏"}
          >
            {state.tickPaneOpen ? "收起分笔" : "分笔明细"}
          </button>
        </div>
      </div>

      {/* Row 2: Timeshare Mode Selector (当日 / 3日 / 5日 / 历史日期) + Summary Metrics */}
      <div className="ts-subbar">
        <div className="ts-subbar-left">
          <div className="adjust-seg" role="group" aria-label="分时模式">
            {TIMESHARE_MODE_OPTIONS.map((opt) => (
              <button
                key={opt.value}
                type="button"
                className={state.mode === opt.value ? "active" : ""}
                disabled={state.loadingTimeshare}
                aria-pressed={state.mode === opt.value}
                onClick={() => {
                  if (opt.value === "history") {
                    const nextDate =
                      state.tradeDate || defaultHistoryTradeDate();
                    onModeChange("history", nextDate);
                  } else {
                    onModeChange(opt.value, "");
                  }
                }}
              >
                {opt.label}
              </button>
            ))}
          </div>

          <input
            type="date"
            className="ts-date-input mono"
            aria-label="选择历史分时日期"
            value={state.tradeDate || bundle?.tradeDates[bundle.tradeDates.length - 1] || ""}
            max={new Date().toISOString().slice(0, 10)}
            disabled={state.loadingTimeshare}
            onChange={(event) => {
              const val = event.currentTarget.value;
              if (val) onModeChange("history", val);
            }}
          />
        </div>

        <div className="ts-subbar-metrics mono">
          {bundle ? (
            <>
              <span>
                昨收{" "}
                <strong>
                  {formatPrice(bundle.preClose, effectiveDecimals)}
                </strong>
              </span>
              <span>
                高{" "}
                <strong
                  className={directionClass(
                    bundle.summary.high !== null
                      ? bundle.summary.high - bundle.preClose
                      : null,
                  )}
                >
                  {formatPrice(bundle.summary.high, effectiveDecimals)}
                </strong>
              </span>
              <span>
                低{" "}
                <strong
                  className={directionClass(
                    bundle.summary.low !== null
                      ? bundle.summary.low - bundle.preClose
                      : null,
                  )}
                >
                  {formatPrice(bundle.summary.low, effectiveDecimals)}
                </strong>
              </span>
              {ticks?.supported && ticks.totalTicks > 0 ? (
                <span>
                  {coverageWarning ? "样本主力净流入" : "主力净流入"}{" "}
                  <strong className={directionClass(ticks.mainNetInflow)}>
                    {formatSignedCompactMoney(
                      ticks.mainNetInflow,
                      effectiveCurrency,
                    )}
                  </strong>
                </span>
              ) : null}
            </>
          ) : null}
        </div>
      </div>

      {chartStale || ticksStale || coverageWarning ? (
        <div className="ts-data-status" role="status">
          {chartStale ? (
            <span title={state.timeshareError}>
              分时刷新失败，保留上次数据
              {state.lastUpdatedAt ? <>（{state.lastUpdatedAt}）</> : null}
            </span>
          ) : null}
          {ticksStale ? (
            <span title={state.ticksError}>
              分笔刷新失败，保留上次数据
              {ticksUpdatedAt ? <>（{ticksUpdatedAt}）</> : null}
            </span>
          ) : null}
          {coverageWarning ? (
            <span>部分分笔 · {coverageWarning}，统计仅涵盖已返回的成交。</span>
          ) : null}
        </div>
      ) : null}

      {/* Main Split Body: Left Timeshare Canvas + Right Collapsible Tick-by-Tick Pane */}
      <div className="ts-body">
        <div className="ts-chart-col" ref={stageRef}>
          <canvas
            ref={canvasRef}
            className="ts-canvas"
            aria-label={`${code} 分时走势图`}
            onMouseMove={handleMouseMove}
            onMouseLeave={() => setHoverIndex(null)}
          />

          {/* Top-Left Readout HUD */}
          {activePoint && bundle ? (
            <div className="ohlcv-hud ts-hud" aria-live="polite">
              <span
                className={`ohlcv-badge mono ${isHovering ? "hovering" : ""}`}
              >
                {bundle.isMultiDay
                  ? `${activePoint.date.slice(5)} ${activePoint.time}`
                  : `${isHovering || chartStale ? "" : "最新 "}${activePoint.time}`}
              </span>
              <span className="ohlcv-field">
                <span className="k">价</span>
                <span
                  className={`v num ${directionClass(
                    activePoint.change ?? activePoint.price - bundle.preClose,
                  )}`}
                >
                  {formatPrice(activePoint.price, effectiveDecimals)}
                </span>
              </span>
              <span className="ohlcv-field">
                <span className="k">均</span>
                <span className="v num ts-avg-val">
                  {formatPrice(activePoint.avg, effectiveDecimals)}
                </span>
              </span>
              <span className="ohlcv-field">
                <span className="k">涨跌</span>
                <span
                  className={`v num ${directionClass(activePoint.changePercent)}`}
                >
                  {formatSignedPrice(activePoint.change, effectiveDecimals)}{" "}
                  {formatSignedPercent(activePoint.changePercent, 2)}
                </span>
              </span>
              <span className="ohlcv-field">
                <span className="k">量</span>
                <span className="v num">
                  {formatVolumeWithUnit(activePoint.volume, volumeUnit)}
                </span>
              </span>
              {activeInflow ? (
                <span className="ohlcv-field">
                  <span className="k">{coverageWarning ? "样本主力" : "主力"}</span>
                  <span
                    className={`v num ${directionClass(activeInflow.mainNet)}`}
                  >
                    {formatSignedCompactMoney(
                      activeInflow.mainNet,
                      effectiveCurrency,
                    )}
                  </span>
                </span>
              ) : null}
            </div>
          ) : null}

          {state.loadingTimeshare && !hasPoints ? (
            <div className="chart-overlay" role="status" aria-live="polite">
              <span className="spinner large" aria-hidden="true" />
              <p>正在加载 {code} 分时走势…</p>
            </div>
          ) : null}

          {!state.loadingTimeshare && state.timeshareError && !hasPoints ? (
            <div className="chart-overlay error" role="alert">
              <p className="chart-overlay-title">分时走势加载失败</p>
              <p className="chart-overlay-detail">{state.timeshareError}</p>
              <button type="button" className="btn-primary" onClick={onRefresh}>
                重试加载分时
              </button>
            </div>
          ) : null}

          {!state.loadingTimeshare && !state.timeshareError && !hasPoints ? (
            <div className="chart-overlay" role="status">
              <p>当前日期暂无可展示的分时数据（可能为休市或非交易日）。</p>
              <button
                type="button"
                className="btn-secondary"
                onClick={onRefresh}
              >
                重新查询
              </button>
            </div>
          ) : null}
        </div>

        {/* Right Collapsible Tick-by-Tick Transactions Pane */}
        {state.tickPaneOpen ? (
          <aside className="tick-side-pane" aria-label="分笔成交与大单统计">
            <div className="tick-pane-header">
              <div className="tick-pane-title">
                <span>{coverageWarning ? "分笔样本" : "分笔成交"}</span>
                {ticks?.supported ? (
                  <span className="tick-count-pill mono">
                    {qtyFormat.format(ticks.totalTicks)} 笔
                  </span>
                ) : null}
              </div>
              {state.loadingTicks ? (
                <span className="spinner" aria-hidden="true" />
              ) : null}
            </div>

            {ticks && !ticks.supported ? (
              <div className="tick-empty-state">
                <p className="tick-empty-title">指数无分笔明细</p>
                <p className="tick-empty-desc">
                  {ticks.unsupportedReason ??
                    "指数类标的不提供逐笔买卖成交数据。"}
                </p>
              </div>
            ) : state.ticksError && !ticks?.totalTicks ? (
              <div className="tick-empty-state error">
                <p className="tick-empty-title">分笔加载失败</p>
                <p className="tick-empty-desc">{state.ticksError}</p>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={onForceRefresh}
                >
                  重试拉取分笔
                </button>
              </div>
            ) : ticks && ticks.totalTicks === 0 ? (
              <div className="tick-empty-state">
                <p className="tick-empty-title">所选交易日暂无分笔</p>
              </div>
            ) : ticks ? (
              <>
                {/* 4-Tier Order Bucket Breakdown */}
                <div className="tick-buckets">
                  {ticks.bucketStats.map((bucket) => {
                    const isSelected = state.tierFilter === bucket.tier;
                    const tierCol = TIER_COLORS[bucket.tier] ?? "#475569";
                    return (
                      <button
                        key={bucket.tier}
                        type="button"
                        className={`tick-bucket-row ${isSelected ? "selected" : ""}`}
                        onClick={() =>
                          onTierFilterChange(
                            isSelected
                              ? 0
                              : (bucket.tier as TickTierFilter),
                          )
                        }
                        title={`点击筛选 ${bucket.label} · 买 ${bucket.buyCount} 笔 (${formatCompactMoney(bucket.buyAmount, effectiveCurrency)}) / 卖 ${bucket.sellCount} 笔 (${formatCompactMoney(bucket.sellAmount, effectiveCurrency)})`}
                      >
                        <div className="tb-top">
                          <span className="tb-label">
                            <span
                              className="tb-dot"
                              style={{ background: tierCol }}
                              aria-hidden="true"
                            />
                            <span>{bucket.label}</span>
                          </span>
                          <span
                            className={`tb-net num ${directionClass(bucket.netInflow)}`}
                          >
                            {formatSignedCompactMoney(
                              bucket.netInflow,
                              effectiveCurrency,
                            )}
                          </span>
                        </div>
                        <div className="tb-bar" aria-hidden="true">
                          <span
                            className="tb-seg buy"
                            style={{ width: `${bucket.buyPercent}%` }}
                          />
                          <span
                            className="tb-seg neutral"
                            style={{ width: `${bucket.neutralPercent}%` }}
                          />
                          <span
                            className="tb-seg sell"
                            style={{ width: `${bucket.sellPercent}%` }}
                          />
                        </div>
                        <div className="tb-sub mono">
                          <span className="up">买 {bucket.buyCount}</span>
                          <span className="down">卖 {bucket.sellCount}</span>
                          <span>
                            额{" "}
                            {formatCompactMoney(
                              bucket.totalAmount,
                              effectiveCurrency,
                            )}
                          </span>
                        </div>
                      </button>
                    );
                  })}
                </div>

                {/* Filter & Pagination Bar */}
                <div className="tick-filter-bar">
                  <select
                    className="tick-tier-select"
                    aria-label="按金额档位筛选分笔"
                    value={state.tierFilter}
                    onChange={(event) =>
                      onTierFilterChange(
                        Number(event.currentTarget.value) as TickTierFilter,
                      )
                    }
                  >
                    {TICK_TIER_OPTIONS.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                      </option>
                    ))}
                  </select>

                  <div className="tick-pager mono">
                    <button
                      type="button"
                      disabled={paginatedTicks.safePage <= 1}
                      onClick={() =>
                        onTickPageChange(paginatedTicks.safePage - 1)
                      }
                      aria-label="上一页"
                    >
                      ‹
                    </button>
                    <span>
                      {paginatedTicks.safePage}/{paginatedTicks.totalPages}
                    </span>
                    <button
                      type="button"
                      disabled={
                        paginatedTicks.safePage >= paginatedTicks.totalPages
                      }
                      onClick={() =>
                        onTickPageChange(paginatedTicks.safePage + 1)
                      }
                      aria-label="下一页"
                    >
                      ›
                    </button>
                  </div>
                </div>

                {/* Reverse-Chronological Tick Table */}
                <div className="tick-table-wrap">
                  {paginatedTicks.rows.length > 0 ? (
                    <table className="tick-table">
                      <thead>
                        <tr>
                          {ticks.isMultiDay ? <th scope="col">日期</th> : null}
                          <th scope="col">时间</th>
                          <th scope="col">价格</th>
                          <th scope="col">
                            量{ticks.volumeUnit ? `(${ticks.volumeUnit})` : ""}
                          </th>
                          <th scope="col">额</th>
                          <th scope="col">向</th>
                        </tr>
                      </thead>
                      <tbody>
                        {paginatedTicks.rows.map((row) => {
                          const sideCls =
                            row.side === 0
                              ? "up"
                              : row.side === 1
                                ? "down"
                                : "flat";
                          const priceCls = bundle
                            ? directionClass(row.price - bundle.preClose)
                            : "flat";
                          return (
                            <tr
                              key={`${row.date}-${row.seq}`}
                              className={row.tier <= 2 ? `tier-${row.tier}` : ""}
                            >
                              {ticks.isMultiDay ? (
                                <td className="mono tick-date-cell">
                                  {row.date.slice(5)}
                                </td>
                              ) : null}
                              <td className="mono">{row.time}</td>
                              <td className={`num ${priceCls}`}>
                                {formatPrice(row.price, effectiveDecimals)}
                              </td>
                              <td className="num">
                                {qtyFormat.format(row.volume)}
                              </td>
                              <td className="num">
                                {formatCompactMoney(row.amount, "")}
                              </td>
                              <td className={`tick-side ${sideCls}`}>
                                {row.sideLabel}
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  ) : (
                    <div className="tick-empty-state compact">
                      <p className="tick-empty-desc">当前档位暂无匹配分笔。</p>
                    </div>
                  )}
                </div>
              </>
            ) : (
              <div className="tick-empty-state">
                <span className="spinner" aria-hidden="true" />
                <p className="tick-empty-desc">正在加载分笔成交…</p>
              </div>
            )}
          </aside>
        ) : null}
      </div>

      {/* Footer */}
      <div className="chart-footer" aria-label="分时区间与数据源信息">
        <div className="chart-footer-meta">
          <span className="mono">
            {bundle && bundle.tradeDates.length > 0
              ? `交易日：${
                  bundle.tradeDates.length > 1
                    ? `${bundle.tradeDates[0]} ~ ${bundle.tradeDates[bundle.tradeDates.length - 1]}（${bundle.tradeDates.length}日 · ${bundle.points.length}点）`
                    : `${bundle.tradeDates[0]}（${bundle.points.length}点）`
                }`
              : "交易日：—"}
          </span>
          {bundle ? (
            <>
              <span className="footer-sep" aria-hidden="true">
                ·
              </span>
              <span className="mono footer-host">
                {bundle.sourceLabel} ({bundle.source}
                {bundle.host ? ` · ${bundle.host}` : ""} ·{" "}
                {formatProvenanceTimezoneShort(bundle.timezone)}时间)
              </span>
            </>
          ) : null}
        </div>
        <div className="chart-footer-right">
          <span className="chart-footer-hint">
            蓝线股价 · 琥珀线均价 · 虚线昨收 · 分笔缓存 5 分钟
          </span>
        </div>
      </div>
    </div>
  );
}
