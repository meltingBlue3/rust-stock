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
  toChartSeriesData,
} from "../kline.ts";
import type { Adjust, DailyBar } from "../types.ts";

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

export type DailyKlineChartProps = {
  code: string;
  bars: DailyBar[];
  updateMeta: KlineUpdateMeta;
  period: string;
  source: string;
  sourceLabel: string;
  host: string | null;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  oldestTradingDate: string | null;
  latestTradingDate: string | null;
  hasMore: boolean;
  loadingInitial: boolean;
  loadingMore: boolean;
  initialError: string;
  pageError: string;
  pageFeedback: PageFeedback;
  onAdjustChange: (adjust: Adjust) => void;
  onReload: () => void;
  onLoadEarlier: (origin: "drag" | "button") => void;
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
  bars,
  updateMeta,
  period,
  source,
  sourceLabel,
  host,
  requestedAdjust,
  actualAdjust,
  oldestTradingDate,
  latestTradingDate,
  hasMore,
  loadingInitial,
  loadingMore,
  initialError,
  pageError,
  pageFeedback,
  onAdjustChange,
  onReload,
  onLoadEarlier,
}: DailyKlineChartProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const chartRef = useRef<IChartApi | null>(null);
  const candleSeriesRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  const volumeSeriesRef = useRef<ISeriesApi<"Histogram"> | null>(null);

  const barByDateRef = useRef<Map<string, DailyBar>>(new Map());
  const programmaticDepthRef = useRef(0);
  const loadDebounceRef = useRef<number | null>(null);
  const ribbonTimerRef = useRef<number | null>(null);

  const [hoveredBar, setHoveredBar] = useState<DailyBar | null>(null);
  const [ribbon, setRibbon] = useState<RibbonState>(null);
  const [volumeTagTop, setVolumeTagTop] = useState<number | null>(null);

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
  }, [seriesData, updateMeta.seq, updateMeta.kind, updateMeta.prependedCount, updateMeta.origin]);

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

  const activeBar = hoveredBar ?? (bars.length > 0 ? bars[bars.length - 1] : null);
  const isHovering = hoveredBar !== null;
  const activePrevClose =
    activeBar && activeBar.changeValue !== null
      ? activeBar.close - activeBar.changeValue
      : activeBar?.open ?? null;

  const adjustMismatch = actualAdjust !== requestedAdjust;
  const hasBars = bars.length > 0;
  const displaySourceLabel = sourceLabel || "通达信 MAC";
  const displaySourceId = source || "tdx-mac";
  const periodLabel = formatPeriodLabel(period || "101");

  return (
    <div className="chart-panel" aria-label="日 K 线与成交量">
      {/* Chart Toolbar: Primary provenance right beside K-line title */}
      <div className="chart-toolbar">
        <div className="chart-tb-left">
          <span className="chart-period-pill">{periodLabel}</span>

          <span
            className={`chart-src-pill ${adjustMismatch ? "fallback" : ""}`}
            title={
              host
                ? `实际数据源：${displaySourceLabel}（${displaySourceId}）· 主站 ${host}`
                : `实际数据源：${displaySourceLabel}（${displaySourceId}）`
            }
          >
            <span className="dot" aria-hidden="true" />
            <span>来源：{displaySourceLabel}</span>
          </span>

          <div
            className="adjust-seg"
            role="group"
            aria-label="复权方式"
          >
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

          <span
            className={`chart-adj-pill ${adjustMismatch ? "warn" : ""}`}
            title={`请求复权：${formatAdjustLabel(requestedAdjust)} · 实际复权：${formatAdjustLabel(actualAdjust)}`}
          >
            实际：{formatAdjustLabel(actualAdjust)}
          </span>

          {latestTradingDate ? (
            <span className="chart-asof-text mono">
              截至 {latestTradingDate}
            </span>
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
                : oldestTradingDate
                  ? `向 ${displaySourceLabel} 加载 ${oldestTradingDate} 之前的更早日 K`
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

      {/* Explicit mismatch or non-destructive pagination error banner */}
      {adjustMismatch ? (
        <div className="chart-notice visible" role="status">
          <div className="chart-notice-left">
            <span>
              当前请求「{formatAdjustLabel(requestedAdjust)}」，数据源「
              {displaySourceLabel}」实际返回「{formatAdjustLabel(actualAdjust)}
              」。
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
            <span>加载更早历史失败：{pageError}</span>
          </div>
          <div className="chart-notice-actions">
            <button
              type="button"
              className="notice-link-btn"
              disabled={loadingMore}
              onClick={() => onLoadEarlier("button")}
            >
              重试加载更早
            </button>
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
                {formatPrice(activeBar.open)}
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
                {formatPrice(activeBar.high)}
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
                {formatPrice(activeBar.low)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">收</span>
              <span
                className={`v num ${directionClass(
                  activeBar.changeValue ?? activeBar.close - activeBar.open,
                )}`}
              >
                {formatPrice(activeBar.close)}
              </span>
            </span>
            <span className="ohlcv-field">
              <span className="k">涨跌</span>
              <span
                className={`v num ${directionClass(activeBar.changePercent)}`}
              >
                {formatSignedPrice(activeBar.changeValue)}{" "}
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

        {/* Floating Left-Edge Paging Ribbon */}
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
              正在连接 {displaySourceLabel} 加载 {code}（
              {formatAdjustLabel(requestedAdjust)}）日 K…
            </p>
          </div>
        ) : null}

        {!loadingInitial && initialError && !hasBars ? (
          <div className="chart-overlay error" role="alert">
            <p className="chart-overlay-title">日 K 数据加载失败</p>
            <p className="chart-overlay-detail">{initialError}</p>
            <button type="button" className="btn-primary" onClick={onReload}>
              重试加载日 K
            </button>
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

      {/* Secondary Chart Footer: Protected History Range + Source Metadata + Hint */}
      <div className="chart-footer" aria-label="历史区间与数据源信息">
        <div className="chart-footer-meta">
          <span className="mono">
            {hasBars && oldestTradingDate && latestTradingDate
              ? `历史区间：${oldestTradingDate} ~ ${latestTradingDate}（共 ${bars.length} 根）`
              : "历史区间：—"}
          </span>
          <span className="footer-sep" aria-hidden="true">
            ·
          </span>
          <span className="mono footer-host">
            {displaySourceLabel} ({displaySourceId}
            {host ? ` · ${host}` : ""})
          </span>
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
