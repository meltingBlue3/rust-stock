import { useEffect, useMemo, useRef, useState } from "react";
import {
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  HistogramSeries,
  LineStyle,
  TickMarkType,
  createChart,
  type CandlestickData,
  type HistogramData,
  type IChartApi,
  type IPriceLine,
  type ISeriesApi,
  type Time,
} from "lightweight-charts";

import {
  ADJUST_OPTIONS,
  DOWN_COLOR,
  EXTRA_AGGREGATED_PERIOD_OPTIONS,
  INITIAL_VISIBLE_BARS,
  LEFT_EDGE_TRIGGER_BARS,
  PRIMARY_PERIOD_OPTIONS,
  RIGHT_LOGICAL_GAP,
  UP_COLOR,
  chartTimeToBarKey,
  computeInitialLogicalRange,
  computeNextLogicalRangeAfterPrepend,
  directionClass,
  formatAdjustLabel,
  formatAmountWithCurrency,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatUtcChartTimestamp,
  formatVolumeAxis,
  formatVolumeWithUnit,
  hasLoadedAdjustMismatch,
  isMinutePeriod,
  toChartSeriesData,
  type KlineUpdateMeta,
  type LoadedSeriesMeta,
  type LogicalRange,
  type PageFeedback,
} from "../kline.ts";
import { formatProvenanceTimezoneShort, instrumentKey } from "../quotes.ts";
import { barTimeInTimezone, drawingTools, signalLabels, type ChartHighlight, type SignalEvent, type SignalSettings } from "../chartStudies.ts";
import type { ChartTarget } from "../scan.ts";
import { ChartStudySidebar, ChartStudyToolbar } from "./ChartStudyControls.tsx";
import { useChartStudies } from "./useChartStudies.ts";
import type {
  Adjust,
  AlertEvent,
  DailyBar,
  PeriodCode,
  PriceAlert,
} from "../types.ts";

export type DailyKlineChartProps = {
  code: string;
  activeKey?: string;
  stockName?: string;
  currency?: string;
  priceDecimals?: number;
  hideAdjust?: boolean;
  quickIndexReturnLabel?: string | null;
  bars: DailyBar[];
  loaded: LoadedSeriesMeta | null;
  updateMeta: KlineUpdateMeta;
  requestedPeriod: PeriodCode;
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
  referencePrices?: import("../trading.ts").ReferenceLine[];
  onPeriodChange: (period: PeriodCode) => void;
  onAdjustChange: (adjust: Adjust) => void;
  onReload: () => void;
  onReloadWithSource: (source: string) => void;
  onLoadEarlier: (origin: "drag" | "button") => void;
  onOpenAlerts: () => void;
  onSwitchToTimeshare?: () => void;
  onSwitchToAuction?: () => void;
  onExitQuickIndex?: () => void;
  active?: boolean;
  signalSettings?: SignalSettings;
  onSignalSettings?: (settings: SignalSettings) => void;
  signalFocus?: SignalEvent | null;
  scanFocus?: (ChartTarget & { instrumentKey: string; id: number }) | null;
  recentSignals?: SignalEvent[];
};

type RibbonState = {
  type: "loading" | "success" | "exhausted" | "error";
  text: string;
} | null;

const MINUTE_OPTIONS = PRIMARY_PERIOD_OPTIONS.filter(
  (opt) => opt.group === "minute",
);
const DAILY_OPTIONS = PRIMARY_PERIOD_OPTIONS.filter(
  (opt) => opt.group === "daily",
);

export function DailyKlineChart({
  code,
  activeKey,
  stockName,
  currency = "CNY",
  priceDecimals = 2,
  hideAdjust = false,
  quickIndexReturnLabel = null,
  bars,
  loaded,
  updateMeta,
  requestedPeriod,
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
  referencePrices,
  onPeriodChange,
  onAdjustChange,
  onReload,
  onReloadWithSource,
  onLoadEarlier,
  onOpenAlerts,
  onSwitchToTimeshare,
  onSwitchToAuction,
  onExitQuickIndex,
  active = true,
  signalSettings,
  onSignalSettings,
  signalFocus,
  scanFocus,
  recentSignals,
}: DailyKlineChartProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const chartRef = useRef<IChartApi | null>(null);
  const candleSeriesRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  const volumeSeriesRef = useRef<ISeriesApi<"Histogram"> | null>(null);
  const priceLinesRef = useRef<IPriceLine[]>([]);
  const renderedSequenceRef = useRef<number | null>(null);
  const savedViewportRef = useRef<{ seq: number; range: LogicalRange } | null>(null);

  const barByDateRef = useRef<Map<string, DailyBar>>(new Map());
  const isMinuteRef = useRef(false);
  const programmaticDepthRef = useRef(0);
  const loadDebounceRef = useRef<number | null>(null);
  const ribbonTimerRef = useRef<number | null>(null);

  const [hoveredBar, setHoveredBar] = useState<DailyBar | null>(null);
  const [ribbon, setRibbon] = useState<RibbonState>(null);
  const [volumeTagTop, setVolumeTagTop] = useState<number | null>(null);

  const activePeriodCode = loaded?.period ?? requestedPeriod;
  const isMinuteSeries =
    loaded !== null
      ? loaded.barTimeFormat === "datetime" || isMinutePeriod(loaded.period)
      : isMinutePeriod(requestedPeriod);
  isMinuteRef.current = isMinuteSeries;

  const effectiveDecimals = Math.max(priceDecimals, loaded?.priceDecimals ?? 2);
  const volumeUnit = loaded?.volumeUnit ?? "";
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
        secondsVisible: false,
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
      if (!param.point || param.time === undefined) {
        setHoveredBar(null);
        return;
      }
      const key = chartTimeToBarKey(param.time, isMinuteRef.current);
      if (!key) {
        setHoveredBar(null);
        return;
      }
      setHoveredBar(barByDateRef.current.get(key) ?? null);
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
      const range = chart.timeScale().getVisibleLogicalRange();
      const seq = renderedSequenceRef.current;
      savedViewportRef.current = range && seq !== null ? { seq, range } : null;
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

  // Push series data and synchronize minute vs daily+ timeScale formatters.
  const seriesData = useMemo(() => toChartSeriesData(bars), [bars]);

  useEffect(() => {
    const previousCount = barByDateRef.current.size;
    barByDateRef.current = seriesData.barByDate;
    const chart = chartRef.current;
    const candleSeries = candleSeriesRef.current;
    const volumeSeries = volumeSeriesRef.current;
    if (!chart || !candleSeries || !volumeSeries) return;
    const savedViewport = savedViewportRef.current;
    savedViewportRef.current = null;

    chart.applyOptions({
      timeScale: {
        timeVisible: isMinuteSeries,
        secondsVisible: false,
        tickMarkFormatter: isMinuteSeries
          ? (time: Time, tickMarkType: TickMarkType) => {
              if (typeof time !== "number") {
                return chartTimeToBarKey(time, false) ?? "";
              }
              if (tickMarkType === TickMarkType.Year) {
                return formatUtcChartTimestamp(time, "year");
              }
              if (tickMarkType === TickMarkType.Month) {
                return formatUtcChartTimestamp(time, "month");
              }
              if (tickMarkType === TickMarkType.DayOfMonth) {
                return formatUtcChartTimestamp(time, "day");
              }
              return formatUtcChartTimestamp(time, "time");
            }
          : undefined,
      },
      localization: {
        locale: "zh-CN",
        dateFormat: "yyyy-MM-dd",
        timeFormatter: isMinuteSeries
          ? (time: Time) =>
              typeof time === "number"
                ? formatUtcChartTimestamp(time, "full")
                : (chartTimeToBarKey(time, false) ?? "")
          : undefined,
      },
    });

    if (seriesData.candles.length === 0) {
      renderedSequenceRef.current = null;
      runProgrammaticRange(() => {
        candleSeries.setData([]);
        volumeSeries.setData([]);
      });
      setHoveredBar(null);
      return;
    }

    const previousRange = chart.timeScale().getVisibleLogicalRange() ??
      (savedViewport && savedViewport.seq + 1 === updateMeta.seq ? savedViewport.range : null);
    runProgrammaticRange(() => {
      candleSeries.setData(seriesData.candles as CandlestickData<Time>[]);
      volumeSeries.setData(seriesData.volumes as HistogramData<Time>[]);
      renderedSequenceRef.current = updateMeta.seq;

      if (savedViewport?.seq === updateMeta.seq) {
        chart.timeScale().setVisibleLogicalRange(savedViewport.range);
      } else if (updateMeta.kind === "refresh" && previousRange) {
        const advance = previousRange.to >= previousCount - 1 ? Math.max(0, seriesData.candles.length - previousCount) : 0;
        chart.timeScale().setVisibleLogicalRange({ from: previousRange.from + advance, to: previousRange.to + advance });
      } else if (updateMeta.kind === "prepend" && updateMeta.prependedCount > 0) {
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
    isMinuteSeries,
    updateMeta.seq,
    updateMeta.kind,
    updateMeta.prependedCount,
    updateMeta.origin,
  ]);

  const times = useMemo(() => seriesData.candles.map((bar) => bar.time as Time), [seriesData]);
  const focus = useMemo<ChartHighlight | null>(() => {
    if (scanFocus && scanFocus.instrumentKey === activeKey && scanFocus.period === activePeriodCode) {
      return { ...scanFocus, id: "scan:" + scanFocus.id };
    }
    if (!signalFocus || signalFocus.instrumentKey !== activeKey || signalFocus.period !== activePeriodCode) return null;
    let time = signalFocus.signal.time;
    if (isMinuteSeries && loaded?.timezone) {
      try { time = barTimeInTimezone(signalFocus.barEpoch, loaded.timezone); } catch { /* Use the event's original bar time. */ }
    }
    return { id: "signal:" + signalFocus.id, time, signal: { ...signalFocus.signal, time } };
  }, [scanFocus, signalFocus, activeKey, activePeriodCode, isMinuteSeries, loaded?.timezone]);
  const controls = useChartStudies({
    chartRef, candleRef: candleSeriesRef, volumeRef: volumeSeriesRef, hostRef: containerRef,
    bars, times, period: activePeriodCode as PeriodCode, instrumentKey: activeKey, stockName, loaded,
    settings: signalSettings, focus, active, chartSeq: updateMeta.seq,
    allowObserve: !loadingInitial && !initialError && !focus && updateMeta.kind !== "prepend" && loaded?.instrumentKey === activeKey,
  });
  const lastFocusLoad = useRef("");
  const centeredFocus = useRef("");
  const focusSeries = loaded
    ? JSON.stringify([loaded.instrumentKey, loaded.period, loaded.source, loaded.actualAdjust, loaded.timezone])
    : "";
  useEffect(() => {
    if (!focus || loadingInitial) {
      centeredFocus.current = "";
      lastFocusLoad.current = "";
      return;
    }
    if (!active || loadingMore || loaded?.instrumentKey !== activeKey || !bars.length) return;
    const focusKey = `${focus.id}|${focusSeries}`;
    if (centeredFocus.current === focusKey) return;
    const chart = chartRef.current;
    const index = bars.findIndex((bar) => bar.tradingDate === focus.time);
    if (index >= 0 && chart) {
      centeredFocus.current = focusKey;
      lastFocusLoad.current = "";
      runProgrammaticRange(() => chart.timeScale().setVisibleLogicalRange({ from: Math.max(0, index - 34), to: index + 34 }));
      return;
    }
    const key = `${focusKey}|${bars[0].tradingDate}`;
    if (hasMore && !pageError && bars[0].tradingDate > focus.time && lastFocusLoad.current !== key) {
      lastFocusLoad.current = key;
      onLoadEarlier("button");
    }
  }, [focus, focusSeries, active, loadingInitial, loadingMore, loaded?.instrumentKey, activeKey, bars, hasMore, pageError, onLoadEarlier]);

  // Keep candlestick price axis precision aligned with active instrument (e.g. 3 decimals for ETFs/HK penny).
  useEffect(() => {
    const candleSeries = candleSeriesRef.current;
    if (!candleSeries) return;
    candleSeries.applyOptions({
      priceFormat: {
        type: "price",
        precision: effectiveDecimals,
        minMove: effectiveDecimals === 3 ? 0.001 : 0.01,
      },
    });
  }, [effectiveDecimals]);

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
        title: `${triggered ? "⚡ 已触发" : "🔔 预警"} ${op} ${alert.threshold.toFixed(effectiveDecimals)}`,
      });
      priceLinesRef.current.push(line);
    }
    for (const reference of referencePrices ?? []) {
      priceLinesRef.current.push(candleSeries.createPriceLine({
        ...reference,
        lineWidth: 1,
        lineStyle: LineStyle.Dashed,
        axisLabelVisible: true,
      }));
    }
  }, [alerts, recentEvents, referencePrices, bars.length, code, activeKey, effectiveDecimals]);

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
      : (activeBar?.open ?? null);

  const adjustMismatch = hasLoadedAdjustMismatch(loaded);
  const hasBars = bars.length > 0;
  const periodLabel = formatPeriodLabel(activePeriodCode);
  const requestedPeriodLabel = formatPeriodLabel(requestedPeriod);
  const isExtraPeriodActive = EXTRA_AGGREGATED_PERIOD_OPTIONS.some(
    (opt) => opt.code === requestedPeriod,
  );
  const canSwitchExToEastMoneyAdjust =
    adjustMismatch && loaded?.source === "tdx-mac-ex";

  const activeAlertCount = alerts.filter(
    (a) =>
      a.enabled && (activeKey ? instrumentKey(a) === activeKey : a.tsCode === code),
  ).length;
  const hasTriggeredAlert = recentEvents.some(
    (ev) =>
      ev.acknowledgedAt === null &&
      (activeKey ? instrumentKey(ev) === activeKey : ev.tsCode === code),
  );

  return (
    <div className="chart-panel" aria-label="多周期 K 线与成交量">
      {/* Row 1: 10-Period Selector + Extra Aggregated Periods + Dynamic Adjust */}
      <div className="chart-toolbar chart-toolbar-periods">
        <div className="chart-tb-left">
          <div className="period-seg" role="group" aria-label="K 线周期">
            {onSwitchToTimeshare ? (
              <>
                <button
                  type="button"
                  aria-pressed="false"
                  onClick={onSwitchToTimeshare}
                  title="切换至分时走势与全量分笔（保留当前 K 线状态）"
                >
                  分时
                </button>
                {onSwitchToAuction ? <button type="button" onClick={onSwitchToAuction}>竞价</button> : null}
                <span className="period-seg-sep" aria-hidden="true" />
              </>
            ) : null}
            {MINUTE_OPTIONS.map((opt) => (
              <button
                key={opt.code}
                type="button"
                className={requestedPeriod === opt.code ? "active" : ""}
                disabled={loadingInitial || loadingMore}
                aria-pressed={requestedPeriod === opt.code}
                onClick={() => onPeriodChange(opt.code)}
              >
                {opt.shortLabel}
              </button>
            ))}
            <span className="period-seg-sep" aria-hidden="true" />
            {DAILY_OPTIONS.map((opt) => (
              <button
                key={opt.code}
                type="button"
                className={requestedPeriod === opt.code ? "active" : ""}
                disabled={loadingInitial || loadingMore}
                aria-pressed={requestedPeriod === opt.code}
                onClick={() => onPeriodChange(opt.code)}
              >
                {opt.shortLabel}
              </button>
            ))}
          </div>

          <select
            className={`period-extra-select ${isExtraPeriodActive ? "active" : ""}`}
            aria-label="更多聚合周期"
            disabled={loadingInitial || loadingMore}
            value={isExtraPeriodActive ? requestedPeriod : ""}
            onChange={(event) => {
              const val = event.currentTarget.value as PeriodCode | "";
              if (val) onPeriodChange(val);
            }}
          >
            <option value="">更多周期</option>
            {EXTRA_AGGREGATED_PERIOD_OPTIONS.map((opt) => (
              <option key={opt.code} value={opt.code}>
                {opt.label}
              </option>
            ))}
          </select>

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
              <span>{loaded.sourceLabel}</span>
            </span>
          ) : (
            <span className="chart-src-pill pending">
              <span className="dot" aria-hidden="true" />
              <span>{loadingInitial ? "连接中…" : "未加载"}</span>
            </span>
          )}

          {loaded && (!hideAdjust || adjustMismatch) ? (
            <span
              className={`chart-adj-pill ${adjustMismatch ? "warn" : ""}`}
              title={`请求复权：${formatAdjustLabel(loaded.requestedAdjust)} · 实际复权：${formatAdjustLabel(loaded.actualAdjust)}`}
            >
              实际：{formatAdjustLabel(loaded.actualAdjust)}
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
            className={`page-btn ${!hasMore && hasBars ? "exhausted" : ""}`}
            disabled={loadingInitial || loadingMore || !hasBars || !hasMore}
            onClick={() => onLoadEarlier("button")}
            title={
              !hasMore && hasBars
                ? "已加载至当前数据源最早历史记录"
                : oldestTradingDate && loaded
                  ? `向 ${loaded.sourceLabel} 加载 ${oldestTradingDate} 之前的更早 ${periodLabel}`
                  : `加载更早历史 ${periodLabel}`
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
                <span>暂无更早</span>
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
            title={`重新拉取近期 ${requestedPeriodLabel}`}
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
              title="回到最近 90 根 K 线"
            >
              重置
            </button>
          </div>
        </div>
      </div>

      {/* Explicit mismatch banner when loaded response returned a different adjust */}
      {adjustMismatch && loaded ? (
        <div className="chart-notice visible" role="status">
          <div className="chart-notice-left">
            <span>
              当前请求「{formatAdjustLabel(loaded.requestedAdjust)}」，数据源「
              {loaded.sourceLabel}」实际返回「
              {formatAdjustLabel(loaded.actualAdjust)}」。当前序列用于图表展示，信号监控要求复权口径一致。
            </span>
          </div>
          {canSwitchExToEastMoneyAdjust ? (
            <div className="chart-notice-actions">
              <button
                type="button"
                className="notice-link-btn"
                disabled={loadingInitial || loadingMore}
                onClick={() => onReloadWithSource("eastmoney")}
              >
                切至东方财富获取{formatAdjustLabel(loaded.requestedAdjust)}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      {initialError && hasBars ? (
        <div className="chart-notice visible error" role="alert">
          <div className="chart-notice-left">
            <span>
              刷新{requestedPeriodLabel}失败：{initialError}
            </span>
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

      <ChartStudyToolbar controls={controls} settings={signalSettings} decimals={effectiveDecimals} onSettings={onSignalSettings} canDraw={hasBars && !loadingInitial} />
      {controls.error || controls.analysisError ? <div className="chart-notice visible error" role="alert">{controls.error || controls.analysisError}</div> : null}
      <div className="chart-study-layout">
        <ChartStudySidebar controls={controls} period={activePeriodCode as PeriodCode} settings={signalSettings} onSettings={onSignalSettings} />
        <div className={`chart-stage ${controls.tool !== "cursor" ? "drawing-active" : ""}`}>
        <div
          ref={containerRef}
          className="lwc-host"
          aria-label={`${code} ${periodLabel}图`}
        />
        {controls.tool !== "cursor" ? <span className="chart-drawing-guide" title="测量框红绿成交量按 K 线方向估算">
          {drawingTools[controls.tool][0]} · 点击第 {controls.anchorCount + 1}/{drawingTools[controls.tool][1]} 个锚点 · Esc 取消 · Ctrl+Z 撤销
        </span> : null}
        {focus && !loadingInitial && !loadingMore && !bars.some((bar) => bar.tradingDate === focus.time) &&
          (!hasMore || Boolean(pageError) || bars[0]?.tradingDate <= focus.time) ?
          <span className="chart-drawing-guide">当前数据源没有 {focus.time} 的目标 K 线</span> : null}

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
                {formatPrice(activeBar.open, effectiveDecimals)}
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
                {formatPrice(activeBar.high, effectiveDecimals)}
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
                {formatPrice(activeBar.low, effectiveDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">收</span>
              <span
                className={`v num ${directionClass(
                  activeBar.changeValue ?? activeBar.close - activeBar.open,
                )}`}
              >
                {formatPrice(activeBar.close, effectiveDecimals)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">涨跌</span>
              <span
                className={`v num ${directionClass(activeBar.changePercent)}`}
              >
                {formatSignedPrice(activeBar.changeValue, effectiveDecimals)}{" "}
                {formatSignedPercent(activeBar.changePercent, 2)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">量</span>
              <span className="v num">
                {formatVolumeWithUnit(activeBar.volume, volumeUnit)}
              </span>
            </span>
            {activeBar.amount > 0 ? (
              <span className="ohlcv-field">
                <span className="k">额</span>
                <span className="v num">
                  {formatAmountWithCurrency(activeBar.amount, currency)}
                </span>
              </span>
            ) : null}
            {activeBar.turnoverRate !== null ? (
              <span className="ohlcv-field">
                <span className="k">换手</span>
                <span className="v num">
                  {activeBar.turnoverRate.toFixed(2)}%
                </span>
              </span>
            ) : null}
            {isHovering ? (controls.analysis?.signals ?? []).filter((signal) =>
              signal.time === activeBar.tradingDate && controls.studies.includes(signal.kind.startsWith("tema") ? "tema" : "signal"),
            ).map((signal) => {
              const event = recentSignals?.find((event) => event.instrumentKey === activeKey && event.period === activePeriodCode && event.signal.time === signal.time && event.signal.kind === signal.kind);
              return <span className="signal-hud" key={signal.kind} title={event?.delivery}>
                {signalLabels[signal.kind]} · {signal.reasons.join(" · ")}{event ? ` · ${event.origin === "chart" ? "图表" : "后台"}已登记去重` : ""}
              </span>;
            }) : null}
          </div>
        ) : null}

        {/* Subtle volume pane unit tag positioned cleanly inside the lower volume pane */}
        {hasBars && volumeTagTop !== null && controls.studies.includes("volume") ? (
          <div
            className="volume-pane-tag"
            style={{ top: `${volumeTagTop}px` }}
            aria-hidden="true"
          >
            {volumeUnit ? `成交量（${volumeUnit}）` : "成交量"}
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
              正在加载 {code} {requestedPeriodLabel}
              {!hideAdjust ? `（${formatAdjustLabel(requestedAdjust)}）` : ""}…
            </p>
          </div>
        ) : null}

        {!loadingInitial && initialError && !hasBars ? (
          <div className="chart-overlay error" role="alert">
            <p className="chart-overlay-title">
              {requestedPeriodLabel}加载失败
            </p>
            <p className="chart-overlay-detail">{initialError}</p>
            <button type="button" className="btn-primary" onClick={onReload}>
              重试加载{requestedPeriodLabel}
            </button>
          </div>
        ) : null}

        {!loadingInitial && !initialError && !hasBars ? (
          <div className="chart-overlay" role="status">
            <p>当前标的暂无可展示的{requestedPeriodLabel}历史数据。</p>
            <button type="button" className="btn-secondary" onClick={onReload}>
              重新查询
            </button>
          </div>
        ) : null}
        </div>
      </div>

      {/* Secondary Chart Footer: Protected History Range + Loaded Source Metadata + Hint */}
      <div className="chart-footer" aria-label="历史区间与数据源信息">
        <div className="chart-footer-meta">
          <span className="mono">
            {loaded && hasBars && oldestTradingDate && latestTradingDate
              ? `历史区间：${oldestTradingDate} ~ ${latestTradingDate}（共 ${bars.length} 根 · ${periodLabel}）`
              : "历史区间：—"}
          </span>
          {loaded ? (
            <>
              <span className="footer-sep" aria-hidden="true">
                ·
              </span>
              <span className="mono footer-host">
                {loaded.sourceLabel} ({loaded.source}
                {loaded.host ? ` · ${loaded.host}` : ""} ·{" "}
                {formatProvenanceTimezoneShort(loaded.timezone)}时间)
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
