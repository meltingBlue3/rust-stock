import { useEffect, useMemo, useRef, useState } from "react";
import {
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  HistogramSeries,
  LineStyle,
  createChart,
  type BusinessDay,
  type IChartApi,
  type IPriceLine,
  type ISeriesApi,
  type Time,
} from "lightweight-charts";

import {
  ADJUST_OPTIONS,
  DOWN_COLOR,
  INITIAL_VISIBLE_BARS,
  LEFT_EDGE_TRIGGER_BARS,
  RIGHT_LOGICAL_GAP,
  UP_COLOR,
  computeInitialLogicalRange,
  computeNextLogicalRangeAfterPrepend,
  directionClass,
  formatAdjustLabel,
  formatAmountYuan,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatVolumeAxis,
  formatVolumeShares,
  hasLoadedAdjustMismatch,
  toChartSeriesData,
  type KlineUpdateMeta,
  type LoadedSeriesMeta,
  type PageFeedback,
} from "../kline.ts";
import { instrumentKey } from "../quotes.ts";
import type { Adjust, AlertEvent, DailyBar, PriceAlert } from "../types.ts";

export type DailyKlineChartProps = {
  code: string;
  activeKey?: string;
  priceDecimals?: number;
  hideAdjust?: boolean;
  bars: DailyBar[];
  loaded: LoadedSeriesMeta | null;
  updateMeta: KlineUpdateMeta;
  requestedAdjust: Adjust;
  loadingInitial: boolean;
  loadingMore: boolean;
  initialError: string;
  pageError: string;
  pageErrorRequiresReload: boolean;
  pageErrorReloadSource: string | null;
  pageErrorReloadSourceLabel: string | null;
  pageFeedback: PageFeedback;
  alerts: PriceAlert[];
  recentEvents: AlertEvent[];
  onAdjustChange: (adjust: Adjust) => void;
  onReload: () => void;
  onReloadWithSource: (source: string) => void;
  onLoadEarlier: (origin: "drag" | "button") => void;
  onOpenAlerts: () => void;
};

type RibbonState = {
  type: "loading" | "success" | "exhausted" | "error";
  text: string;
} | null;

function chartTimeToIsoDate(time: Time | undefined): string | null {
  if (!time) return null;
  if (typeof time === "string") return time;
  if (typeof time === "object" && "year" in time) {
    const bd = time as BusinessDay;
    const y = String(bd.year).padStart(4, "0");
    const m = String(bd.month).padStart(2, "0");
    const d = String(bd.day).padStart(2, "0");
    return `${y}-${m}-${d}`;
  }
  return null;
}

export function DailyKlineChart({
  code,
  activeKey,
  priceDecimals = 2,
  hideAdjust = false,
  bars,
  loaded,
  updateMeta,
  requestedAdjust,
  loadingInitial,
  loadingMore,
  initialError,
  pageError,
  pageErrorRequiresReload,
  pageErrorReloadSource,
  pageErrorReloadSourceLabel,
  pageFeedback,
  alerts,
  recentEvents,
  onAdjustChange,
  onReload,
  onReloadWithSource,
  onLoadEarlier,
  onOpenAlerts,
}: DailyKlineChartProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const chartRef = useRef<IChartApi | null>(null);
  const candleSeriesRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  const volumeSeriesRef = useRef<ISeriesApi<"Histogram"> | null>(null);
  const priceLinesRef = useRef<IPriceLine[]>([]);

  const barByDateRef = useRef<Map<string, DailyBar>>(new Map());
  const programmaticDepthRef = useRef(0);
  const loadDebounceRef = useRef<number | null>(null);
  const ribbonTimerRef = useRef<number | null>(null);

  const [hoveredBar, setHoveredBar] = useState<DailyBar | null>(null);
  const [ribbon, setRibbon] = useState<RibbonState>(null);
  const [volumeTagTop, setVolumeTagTop] = useState<number | null>(null);

  const hasMore = loaded?.hasMore ?? false;
  const oldestTradingDate = loaded?.oldestTradingDate ?? null;
  const latestTradingDate = loaded?.latestTradingDate ?? null;

  const paginationStateRef = useRef({
    hasMore,
    loadingInitial,
    loadingMore,
    hasBars: bars.length > 0,
    oldestTradingDate,
    onLoadEarlier,
  });
  paginationStateRef.current = {
    hasMore,
    loadingInitial,
    loadingMore,
    hasBars: bars.length > 0,
    oldestTradingDate,
    onLoadEarlier,
  };

  function showRibbon(next: RibbonState, autoHideMs = 0) {
    if (ribbonTimerRef.current !== null) {
      window.clearTimeout(ribbonTimerRef.current);
      ribbonTimerRef.current = null;
    }
    setRibbon(next);
    if (next && autoHideMs > 0) {
      ribbonTimerRef.current = window.setTimeout(() => {
        setRibbon(null);
        ribbonTimerRef.current = null;
      }, autoHideMs);
    }
  }

  function runProgrammaticRange(task: () => void) {
    programmaticDepthRef.current += 1;
    try {
      task();
    } finally {
      window.requestAnimationFrame(() => {
        programmaticDepthRef.current = Math.max(
          0,
          programmaticDepthRef.current - 1,
        );
      });
    }
  }

  // Mount Lightweight Charts v5 instance once with two panes (Candlestick + Volume).
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const chart = createChart(container, {
      autoSize: true,
      layout: {
        background: { type: ColorType.Solid, color: "#ffffff" },
        textColor: "#6e8094",
        fontFamily:
          '"Cascadia Mono", "Consolas", "SFMono-Regular", ui-monospace, monospace',
        fontSize: 11,
        attributionLogo: false,
        panes: {
          separatorColor: "#dfe7f0",
          separatorHoverColor: "#9bbce0",
          enableResize: true,
        },
      },
      grid: {
        vertLines: { color: "#f1f4f8" },
        horzLines: { color: "#eef2f7" },
      },
      crosshair: {
        mode: CrosshairMode.Normal,
        vertLine: {
          color: "#64748b",
          width: 1,
          style: LineStyle.Dashed,
          labelBackgroundColor: "#12243a",
        },
        horzLine: {
          color: "#64748b",
          width: 1,
          style: LineStyle.Dashed,
          labelBackgroundColor: "#12243a",
        },
      },
      rightPriceScale: {
        borderColor: "#dce3ec",
        minimumWidth: 70,
      },
      timeScale: {
        borderColor: "#dce3ec",
        rightOffset: RIGHT_LOGICAL_GAP,
        barSpacing: 9,
        minBarSpacing: 2,
        fixLeftEdge: false,
        fixRightEdge: false,
        timeVisible: false,
      },
      localization: {
        locale: "zh-CN",
        dateFormat: "yyyy-MM-dd",
      },
      handleScroll: {
        mouseWheel: true,
        pressedMouseMove: true,
        horzTouchDrag: true,
        vertTouchDrag: false,
      },
      handleScale: {
        axisPressedMouseMove: true,
        mouseWheel: true,
        pinch: true,
      },
    });

    const candleSeries = chart.addSeries(
      CandlestickSeries,
      {
        upColor: UP_COLOR,
        downColor: DOWN_COLOR,
        borderUpColor: UP_COLOR,
        borderDownColor: DOWN_COLOR,
        wickUpColor: UP_COLOR,
        wickDownColor: DOWN_COLOR,
        priceFormat: {
          type: "price",
          precision: 2,
          minMove: 0.01,
        },
      },
      0,
    );
    candleSeries.priceScale().applyOptions({
      scaleMargins: {
        top: 0.14,
        bottom: 0.06,
      },
    });

    const volumeSeries = chart.addSeries(
      HistogramSeries,
      {
        priceFormat: {
          type: "custom",
          formatter: formatVolumeAxis,
          minMove: 1,
        },
        lastValueVisible: false,
        priceLineVisible: false,
      },
      1,
    );
    volumeSeries.priceScale().applyOptions({
      scaleMargins: {
        top: 0.18,
        bottom: 0.02,
      },
    });

    const panes = chart.panes();
    if (panes.length >= 2) {
      panes[0].setStretchFactor(3);
      panes[1].setStretchFactor(1);
    }

    const syncVolumeTagTop = () => {
      const currentPanes = chart.panes();
      if (currentPanes.length >= 2) {
        const top = Math.round(currentPanes[0].getHeight()) + 6;
        if (top > 24) {
          setVolumeTagTop(top);
        }
      }
    };
    window.requestAnimationFrame(syncVolumeTagTop);

    const resizeObserver = new ResizeObserver(() => {
      window.requestAnimationFrame(syncVolumeTagTop);
    });
    resizeObserver.observe(container);
    container.addEventListener("pointerup", syncVolumeTagTop);

    chartRef.current = chart;
    candleSeriesRef.current = candleSeries;
    volumeSeriesRef.current = volumeSeries;

    const handleCrosshairMove = (param: {
      point?: { x: number; y: number };
      time?: Time;
    }) => {
      if (!param.point || !param.time) {
        setHoveredBar(null);
        return;
      }
      const dateStr = chartTimeToIsoDate(param.time);
      if (!dateStr) {
        setHoveredBar(null);
        return;
      }
      setHoveredBar(barByDateRef.current.get(dateStr) ?? null);
    };

    const handleVisibleLogicalRangeChange = (
      range: { from: number; to: number } | null,
    ) => {
      if (programmaticDepthRef.current > 0 || !range) {
        return;
      }
      const barsInfo = candleSeries.barsInLogicalRange(range);
      if (!barsInfo || !Number.isFinite(barsInfo.barsBefore)) {
        return;
      }

      const current = paginationStateRef.current;
      if (barsInfo.barsBefore < LEFT_EDGE_TRIGGER_BARS) {
        if (!current.hasBars || current.loadingInitial || current.loadingMore) {
          return;
        }
        if (!current.hasMore) {
          if (barsInfo.barsBefore <= 1) {
            showRibbon(
              {
                type: "exhausted",
                text: `⇤ 已到达最早历史记录（${current.oldestTradingDate ?? "—"}），暂无更早数据`,
              },
              3200,
            );
          }
          return;
        }
        if (loadDebounceRef.current === null) {
          loadDebounceRef.current = window.setTimeout(() => {
            loadDebounceRef.current = null;
            const latest = paginationStateRef.current;
            if (
              latest.hasMore &&
              latest.hasBars &&
              !latest.loadingInitial &&
              !latest.loadingMore
            ) {
              latest.onLoadEarlier("drag");
            }
          }, 180);
        }
      } else if (loadDebounceRef.current !== null) {
        window.clearTimeout(loadDebounceRef.current);
        loadDebounceRef.current = null;
      }
    };

    chart.subscribeCrosshairMove(handleCrosshairMove);
    chart
      .timeScale()
      .subscribeVisibleLogicalRangeChange(handleVisibleLogicalRangeChange);

    return () => {
      resizeObserver.disconnect();
      container.removeEventListener("pointerup", syncVolumeTagTop);
      if (loadDebounceRef.current !== null) {
        window.clearTimeout(loadDebounceRef.current);
        loadDebounceRef.current = null;
      }
      if (ribbonTimerRef.current !== null) {
        window.clearTimeout(ribbonTimerRef.current);
        ribbonTimerRef.current = null;
      }
      chart.unsubscribeCrosshairMove(handleCrosshairMove);
      chart
        .timeScale()
        .unsubscribeVisibleLogicalRangeChange(handleVisibleLogicalRangeChange);
      chart.remove();
      chartRef.current = null;
      candleSeriesRef.current = null;
      volumeSeriesRef.current = null;
    };
  }, []);

  // Push series data and preserve/set visible range on initial load or prepend.
  const seriesData = useMemo(() => toChartSeriesData(bars), [bars]);

  useEffect(() => {
    barByDateRef.current = seriesData.barByDate;
    const chart = chartRef.current;
    const candleSeries = candleSeriesRef.current;
    const volumeSeries = volumeSeriesRef.current;
    if (!chart || !candleSeries || !volumeSeries) return;

    if (seriesData.candles.length === 0) {
      runProgrammaticRange(() => {
        candleSeries.setData([]);
        volumeSeries.setData([]);
      });
      setHoveredBar(null);
      return;
    }

    const previousRange = chart.timeScale().getVisibleLogicalRange();
    runProgrammaticRange(() => {
      candleSeries.setData(seriesData.candles);
      volumeSeries.setData(seriesData.volumes);

      if (updateMeta.kind === "prepend" && updateMeta.prependedCount > 0) {
        const nextRange = computeNextLogicalRangeAfterPrepend(
          previousRange,
          updateMeta.prependedCount,
          seriesData.candles.length,
          updateMeta.origin,
        );
        if (nextRange) {
          chart.timeScale().setVisibleLogicalRange(nextRange);
        }
      } else {
        const initialRange = computeInitialLogicalRange(
          seriesData.candles.length,
          INITIAL_VISIBLE_BARS,
        );
        if (initialRange) {
          chart.timeScale().setVisibleLogicalRange(initialRange);
        }
      }
    });
  }, [
    seriesData,
    updateMeta.seq,
    updateMeta.kind,
    updateMeta.prependedCount,
    updateMeta.origin,
  ]);

  // Keep candlestick price axis precision aligned with active instrument (e.g. 3 decimals for ETFs).
  useEffect(() => {
    const candleSeries = candleSeriesRef.current;
    if (!candleSeries) return;
    candleSeries.applyOptions({
      priceFormat: {
        type: "price",
        precision: priceDecimals,
        minMove: priceDecimals === 3 ? 0.001 : 0.01,
      },
    });
  }, [priceDecimals]);

  // Render active price-alert horizontal dashed lines on the candlestick pane.
  useEffect(() => {
    const candleSeries = candleSeriesRef.current;
    if (!candleSeries) return;

    for (const line of priceLinesRef.current) {
      try {
        candleSeries.removePriceLine(line);
      } catch {
        // Series already disposed
      }
    }
    priceLinesRef.current = [];

    if (bars.length === 0) return;

    const matchesCurrent = (item: {
      market: string;
      kind: string;
      symbol: string;
      tsCode: string;
    }) => (activeKey ? instrumentKey(item) === activeKey : item.tsCode === code);

    const triggeredAlertIds = new Set(
      recentEvents
        .filter((ev) => ev.acknowledgedAt === null && matchesCurrent(ev))
        .map((ev) => ev.alertId),
    );

    for (const alert of alerts) {
      if (
        !alert.enabled ||
        !matchesCurrent(alert) ||
        (alert.ruleType !== "price_above" && alert.ruleType !== "price_below")
      ) {
        continue;
      }
      const triggered = triggeredAlertIds.has(alert.id);
      const op = alert.ruleType === "price_above" ? "≥" : "≤";
      const line = candleSeries.createPriceLine({
        price: alert.threshold,
        color: triggered ? "#c82534" : "#d97706",
        lineWidth: 2,
        lineStyle: LineStyle.Dashed,
        axisLabelVisible: true,
        title: `${triggered ? "⚡ 已触发" : "🔔 预警"} ${op} ${alert.threshold.toFixed(priceDecimals)}`,
      });
      priceLinesRef.current.push(line);
    }
  }, [alerts, recentEvents, bars.length, code, activeKey, priceDecimals]);

  // Mirror pagination status into the floating left-edge ribbon for clear visual feedback.
  useEffect(() => {
    if (pageFeedback.type === "loading") {
      showRibbon({ type: "loading", text: pageFeedback.text });
    } else if (pageFeedback.type === "success") {
      showRibbon({ type: "success", text: pageFeedback.text }, 3600);
    } else if (pageFeedback.type === "exhausted") {
      showRibbon({ type: "exhausted", text: pageFeedback.text }, 3600);
    } else if (pageFeedback.type === "error") {
      showRibbon({ type: "error", text: pageFeedback.text }, 4200);
    } else {
      showRibbon(null);
    }
  }, [pageFeedback]);

  function zoomByFactor(factor: number) {
    const chart = chartRef.current;
    if (!chart || bars.length === 0) return;
    const range = chart.timeScale().getVisibleLogicalRange();
    if (!range) return;
    const span = Math.max(15, range.to - range.from);
    const nextSpan = Math.max(
      15,
      Math.min(bars.length + RIGHT_LOGICAL_GAP, span * factor),
    );
    const nextFrom = Math.max(0, range.to - nextSpan);
    runProgrammaticRange(() => {
      chart.timeScale().setVisibleLogicalRange({
        from: nextFrom,
        to: range.to,
      });
    });
  }

  function resetViewport() {
    const chart = chartRef.current;
    if (!chart || bars.length === 0) return;
    const initialRange = computeInitialLogicalRange(
      bars.length,
      INITIAL_VISIBLE_BARS,
    );
    if (!initialRange) return;
    runProgrammaticRange(() => {
      chart.timeScale().setVisibleLogicalRange(initialRange);
    });
  }

  const activeBar =
    hoveredBar ?? (bars.length > 0 ? bars[bars.length - 1] : null);
  const isHovering = hoveredBar !== null;
  const activePrevClose =
    activeBar && activeBar.changeValue !== null
      ? activeBar.close - activeBar.changeValue
      : activeBar?.open ?? null;

  // Only true when a loaded response actually returned a different adjust than it requested.
  const adjustMismatch = hasLoadedAdjustMismatch(loaded);
  const hasBars = bars.length > 0;
  const periodLabel = formatPeriodLabel(loaded?.period ?? "101");

  const activeAlertCount = alerts.filter((a) =>
    a.enabled && (activeKey ? instrumentKey(a) === activeKey : a.tsCode === code),
  ).length;
  const hasTriggeredAlert = recentEvents.some(
    (ev) =>
      ev.acknowledgedAt === null &&
      (activeKey ? instrumentKey(ev) === activeKey : ev.tsCode === code),
  );
  const isPhase3bPlaceholder = initialError.includes("Phase 3B");

  return (
    <div className="chart-panel" aria-label="日 K 线与成交量">
      {/* Chart Toolbar: Primary provenance reflects strictly loaded series metadata */}
      <div className="chart-toolbar">
        <div className="chart-tb-left">
          <span className="chart-period-pill">{periodLabel}</span>

          {loaded ? (
            <span
              className={`chart-src-pill ${adjustMismatch ? "fallback" : ""}`}
              title={
                loaded.host
                  ? `实际数据源：${loaded.sourceLabel}（${loaded.source}）· 主站 ${loaded.host}`
                  : `实际数据源：${loaded.sourceLabel}（${loaded.source}）`
              }
            >
              <span className="dot" aria-hidden="true" />
              <span>来源：{loaded.sourceLabel}</span>
            </span>
          ) : (
            <span className="chart-src-pill pending">
              <span className="dot" aria-hidden="true" />
              <span>{loadingInitial ? "连接数据源中…" : "来源：未加载"}</span>
            </span>
          )}

          {!hideAdjust ? (
            <div className="adjust-seg" role="group" aria-label="复权方式">
              {ADJUST_OPTIONS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className={requestedAdjust === option.value ? "active" : ""}
                  disabled={loadingInitial || loadingMore}
                  aria-pressed={requestedAdjust === option.value}
                  onClick={() => onAdjustChange(option.value)}
                >
                  {option.label}
                </button>
              ))}
            </div>
          ) : null}

          {loaded ? (
            <span
              className={`chart-adj-pill ${adjustMismatch ? "warn" : ""}`}
              title={`请求复权：${formatAdjustLabel(loaded.requestedAdjust)} · 实际复权：${formatAdjustLabel(loaded.actualAdjust)}`}
            >
              实际：{formatAdjustLabel(loaded.actualAdjust)}
            </span>
          ) : null}

          {loaded && latestTradingDate ? (
            <span className="chart-asof-text mono">
              截至 {latestTradingDate}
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
                : `🔔 预警监控中 (${activeAlertCount})`}
            </button>
          ) : null}
        </div>

        <div className="chart-tb-right">
          <button
            type="button"
            className={`page-btn ${!hasMore && hasBars ? "exhausted" : ""}`}
            disabled={loadingInitial || loadingMore || !hasBars || !hasMore}
            onClick={() => onLoadEarlier("button")}
            title={
              !hasMore && hasBars
                ? "已加载至当前数据源最早历史记录"
                : oldestTradingDate && loaded
                  ? `向 ${loaded.sourceLabel} 加载 ${oldestTradingDate} 之前的更早日 K`
                  : "加载更早历史日 K"
            }
          >
            {loadingMore ? (
              <>
                <span className="spinner" aria-hidden="true" />
                <span>加载中…</span>
              </>
            ) : !hasMore && hasBars ? (
              <>
                <span aria-hidden="true">⇤</span>
                <span>暂无更早数据</span>
              </>
            ) : (
              <>
                <span aria-hidden="true">←</span>
                <span>加载更早</span>
              </>
            )}
          </button>

          <button
            type="button"
            className="chart-icon-btn"
            disabled={loadingInitial || loadingMore}
            onClick={onReload}
            title="重新拉取近期日 K"
          >
            刷新
          </button>

          <span className="tb-sep" aria-hidden="true" />

          <div className="zoom-controls" aria-label="图表缩放">
            <button
              type="button"
              disabled={!hasBars}
              onClick={() => zoomByFactor(0.75)}
              title="放大 K 线"
            >
              +
            </button>
            <button
              type="button"
              disabled={!hasBars}
              onClick={() => zoomByFactor(1.33)}
              title="缩小 K 线"
            >
              −
            </button>
            <button
              type="button"
              className="zoom-reset"
              disabled={!hasBars}
              onClick={resetViewport}
              title="回到最近 90 个交易日"
            >
              重置
            </button>
          </div>
        </div>
      </div>

      {/* Explicit mismatch banner only when a loaded response returned a different adjust */}
      {adjustMismatch && loaded ? (
        <div className="chart-notice visible" role="status">
          <div className="chart-notice-left">
            <span>
              当前请求「{formatAdjustLabel(loaded.requestedAdjust)}」，数据源「
              {loaded.sourceLabel}」实际返回「
              {formatAdjustLabel(loaded.actualAdjust)}」。
            </span>
          </div>
        </div>
      ) : null}

      {initialError && hasBars ? (
        <div className="chart-notice visible error" role="alert">
          <div className="chart-notice-left">
            <span>刷新日 K 失败：{initialError}</span>
          </div>
          <div className="chart-notice-actions">
            <button
              type="button"
              className="notice-link-btn"
              disabled={loadingInitial}
              onClick={onReload}
            >
              重试刷新
            </button>
          </div>
        </div>
      ) : null}

      {pageError && hasBars ? (
        <div className="chart-notice visible error" role="alert">
          <div className="chart-notice-left">
            <span>
              {pageErrorRequiresReload
                ? pageError
                : `加载更早历史失败：${pageError}`}
            </span>
          </div>
          <div className="chart-notice-actions">
            {pageErrorRequiresReload ? (
              <button
                type="button"
                className="notice-link-btn"
                disabled={loadingInitial || loadingMore}
                onClick={() =>
                  pageErrorReloadSource
                    ? onReloadWithSource(pageErrorReloadSource)
                    : onReload()
                }
              >
                {pageErrorReloadSourceLabel
                  ? `重新加载同口径序列（切至${pageErrorReloadSourceLabel}）`
                  : "重新加载同口径序列"}
              </button>
            ) : (
              <button
                type="button"
                className="notice-link-btn"
                disabled={loadingMore}
                onClick={() => onLoadEarlier("button")}
              >
                重试加载更早
              </button>
            )}
          </div>
        </div>
      ) : null}

      {/* Main Lightweight Charts Canvas Stage */}
      <div className="chart-stage">
        <div
          ref={containerRef}
          className="lwc-host"
          aria-label={`${code} ${periodLabel}图`}
        />

        {/* Pinned Top-Left OHLCV Readout */}
        {activeBar ? (
          <div className="ohlcv-hud" aria-live="polite">
            <span className={`ohlcv-badge mono ${isHovering ? "hovering" : ""}`}>
              {isHovering
                ? activeBar.tradingDate
                : `最新 ${activeBar.tradingDate}`}
            </span>
            <span className="ohlcv-field">
              <span className="k">开</span>
              <span
                className={`v num ${directionClass(
                  activePrevClose !== null
                    ? activeBar.open - activePrevClose
                    : null,
                )}`}
              >
                {formatPrice(activeBar.open, priceDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">高</span>
              <span
                className={`v num ${directionClass(
                  activePrevClose !== null
                    ? activeBar.high - activePrevClose
                    : null,
                )}`}
              >
                {formatPrice(activeBar.high, priceDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">低</span>
              <span
                className={`v num ${directionClass(
                  activePrevClose !== null
                    ? activeBar.low - activePrevClose
                    : null,
                )}`}
              >
                {formatPrice(activeBar.low, priceDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">收</span>
              <span
                className={`v num ${directionClass(
                  activeBar.changeValue ?? activeBar.close - activeBar.open,
                )}`}
              >
                {formatPrice(activeBar.close, priceDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">涨跌</span>
              <span
                className={`v num ${directionClass(activeBar.changePercent)}`}
              >
                {formatSignedPrice(activeBar.changeValue, priceDecimals)}{" "}
                {formatSignedPercent(activeBar.changePercent, 2)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">量</span>
              <span className="v num">
                {formatVolumeShares(activeBar.volume)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">额</span>
              <span className="v num">
                {formatAmountYuan(activeBar.amount)}
              </span>
            </span>
            {activeBar.turnoverRate !== null ? (
              <span className="ohlcv-field">
                <span className="k">换手</span>
                <span className="v num">
                  {activeBar.turnoverRate.toFixed(2)}%
                </span>
              </span>
            ) : null}
          </div>
        ) : null}

        {/* Subtle volume pane unit tag positioned cleanly inside the lower volume pane */}
        {hasBars && volumeTagTop !== null ? (
          <div
            className="volume-pane-tag"
            style={{ top: `${volumeTagTop}px` }}
            aria-hidden="true"
          >
            成交量（股）
          </div>
        ) : null}

        {/* Floating Left-Edge Pagination Ribbon */}
        {ribbon ? (
          <div
            className={`left-edge-ribbon visible ${ribbon.type}`}
            role="status"
            aria-live="polite"
          >
            {ribbon.type === "loading" ? (
              <span className="spinner" aria-hidden="true" />
            ) : null}
            <span>{ribbon.text}</span>
          </div>
        ) : null}

        {/* Initial loading / error / empty overlays */}
        {loadingInitial && !hasBars ? (
          <div className="chart-overlay" role="status" aria-live="polite">
            <span className="spinner large" aria-hidden="true" />
            <p>
              正在加载 {code}（{formatAdjustLabel(requestedAdjust)}）日 K…
            </p>
          </div>
        ) : null}

        {!loadingInitial && initialError && !hasBars ? (
          <div
            className={`chart-overlay ${isPhase3bPlaceholder ? "info" : "error"}`}
            role={isPhase3bPlaceholder ? "status" : "alert"}
          >
            <p className="chart-overlay-title">
              {isPhase3bPlaceholder
                ? "跨市场历史 K 线将于 Phase 3B 接入"
                : `${formatAdjustLabel(requestedAdjust)}日 K 加载失败`}
            </p>
            <p className="chart-overlay-detail">{initialError}</p>
            {!isPhase3bPlaceholder ? (
              <button type="button" className="btn-primary" onClick={onReload}>
                重试加载{formatAdjustLabel(requestedAdjust)}日 K
              </button>
            ) : null}
          </div>
        ) : null}

        {!loadingInitial && !initialError && !hasBars ? (
          <div className="chart-overlay" role="status">
            <p>当前标的暂无可展示的日 K 历史数据。</p>
            <button type="button" className="btn-secondary" onClick={onReload}>
              重新查询
            </button>
          </div>
        ) : null}
      </div>

      {/* Secondary Chart Footer: Protected History Range + Loaded Source Metadata + Hint */}
      <div className="chart-footer" aria-label="历史区间与数据源信息">
        <div className="chart-footer-meta">
          <span className="mono">
            {loaded && hasBars && oldestTradingDate && latestTradingDate
              ? `历史区间：${oldestTradingDate} ~ ${latestTradingDate}（共 ${bars.length} 根）`
              : "历史区间：—"}
          </span>
          {loaded ? (
            <>
              <span className="footer-sep" aria-hidden="true">
                ·
              </span>
              <span className="mono footer-host">
                {loaded.sourceLabel} ({loaded.source}
                {loaded.host ? ` · ${loaded.host}` : ""})
              </span>
            </>
          ) : null}
        </div>
        <div className="chart-footer-right">
          <span className="chart-footer-hint">
            拖动平移 · 滚轮缩放 · 左拖至边界或点「加载更早」翻页
          </span>
        </div>
      </div>
    </div>
  );
}
