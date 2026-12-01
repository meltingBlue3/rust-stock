import { invoke } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useMemo, useRef, useState, type RefObject } from "react";
import { LineSeries, LineStyle, type IChartApi, type ISeriesApi, type MouseEventParams, type Time } from "lightweight-charts";
import { chartTimeToBarKey, type LoadedSeriesMeta } from "../kline.ts";
import { currentPriceLimits, defaultRules, drawingTools, studyGroups, type Anchor, type ChartAnalysis, type ChartHighlight, type Drawing, type SignalSettings, type Tool } from "../chartStudies.ts";
import type { DailyBar, PeriodCode } from "../types.ts";
import { ChartDrawingLayer } from "./ChartDrawingLayer.ts";

const defaultStudies = ["volume"];
const settingsKey = "rust-stock.chart-studies.v1";
const allStudyIds = new Set(studyGroups.flatMap((group) => group.items.map(([id]) => id)));
const chartColors = ["#d97706", "#1756a5", "#0e6973", "#7c3aed", "#077b52", "#c82534"];

type Preferences = { collapsed: boolean; studies: string[]; divergence: string };
function loadPreferences(): Preferences {
  const fallback = { collapsed: window.innerWidth <= 1280, studies: defaultStudies, divergence: "rsi" };
  try {
    const stored = JSON.parse(localStorage.getItem(settingsKey) ?? "null") as Partial<Preferences> | null;
    if (stored && Array.isArray(stored.studies)) return {
      collapsed: stored.collapsed ?? fallback.collapsed,
      studies: stored.studies.filter((key) => allStudyIds.has(key)),
      divergence: ["rsi", "macd", "kdj"].includes(stored.divergence ?? "") ? stored.divergence! : "rsi",
    };
  } catch { /* Start with defaults when preferences are unavailable. */ }
  return fallback;
}

const overlays: Record<string, string[]> = { scanMas: ["ma20", "ma60"], ma: ["ma5", "ma20"], boll: ["bollHigh", "ma20", "bollLow"], bbi: ["bbi"], ema: ["ema"], supertrend: ["supertrend"] };
const panes: Record<string, string[]> = { macd: ["dif", "dea", "macd"], kdj: ["kdjK", "kdjD", "kdjJ"], rsi: ["rsi"], weis: ["weis"], bias: ["bias"], profit: ["profit"], mtf: ["mtf"] };

type ChartRef = RefObject<IChartApi | null>;
type CandleRef = RefObject<ISeriesApi<"Candlestick"> | null>;
type VolumeRef = RefObject<ISeriesApi<"Histogram"> | null>;
type Args = {
  chartRef: ChartRef; candleRef: CandleRef; volumeRef: VolumeRef; hostRef: RefObject<HTMLDivElement | null>;
  bars: DailyBar[]; times: Time[]; period: PeriodCode; instrumentKey?: string; stockName?: string; loaded: LoadedSeriesMeta | null;
  settings?: SignalSettings; focus?: ChartHighlight | null; active: boolean; chartSeq: number; allowObserve: boolean;
};

export function useChartStudies({ chartRef, candleRef, volumeRef, hostRef, bars, times, period, instrumentKey, stockName, loaded, settings, focus, active, chartSeq, allowObserve }: Args) {
  const [prefs, setPrefs] = useState(loadPreferences);
  const [computed, setComputed] = useState<{ bars: DailyBar[]; rules: SignalSettings["rules"]; divergence: string; period: string; result: ChartAnalysis } | null>(null);
  const [error, setError] = useState("");
  const [analysisError, setAnalysisError] = useState("");
  const [saved, setSaved] = useState<{ key: string; drawings: Drawing[] } | null>(null);
  const [savedOpen, setSavedOpen] = useState(false);
  const [tool, setTool] = useState<Tool>("cursor");
  const [anchorCount, setAnchorCount] = useState(0);
  const [undoEntries, setUndoEntries] = useState<{ scope: string; drawing: Drawing; anchors?: Anchor[] }[]>([]);
  const [busy, setBusy] = useState(false);
  const layer = useMemo(() => new ChartDrawingLayer(), []);
  const currentDraft = useRef<Anchor[]>([]);
  const instrumentRef = useRef(instrumentKey);
  instrumentRef.current = instrumentKey;
  const rules = settings?.rules ?? defaultRules;
  const chartSound = settings?.chartSound ?? false;
  const showAnalysis = prefs.studies.some((study) => study !== "volume" && study !== "vpvr" && study !== "chip" && study !== "limit") || chartSound || Boolean(focus);
  const analysis = computed?.bars === bars && computed.rules === rules &&
    computed.divergence === prefs.divergence && computed.period === loaded?.period ? computed.result : null;
  const scope = `${instrumentKey}|${period}`;
  const drawings = saved?.key === instrumentKey ? saved?.drawings ?? [] : [];
  const scopedDrawings = useMemo(() => drawings.filter((row) => row.period === period), [drawings, period]);
  const studies = useMemo(() => {
    if (!focus) return prefs.studies;
    const focused = focus.massEnd ? ["mass", "scanMas"] : focus.id.startsWith("scan:") ? ["signal"] : ["signal", "tema"];
    return [...new Set([...prefs.studies, ...focused])];
  }, [prefs.studies, focus]);

  useEffect(() => {
    try { localStorage.setItem(settingsKey, JSON.stringify(prefs)); } catch { /* Preferences remain available in this session. */ }
  }, [prefs]);

  useEffect(() => {
    const candle = candleRef.current;
    if (!candle) return;
    candle.attachPrimitive(layer);
    return () => { if (candleRef.current === candle) candle.detachPrimitive(layer); };
  }, [candleRef, layer]);

  useEffect(() => {
    if (!active || !showAnalysis || !loaded || !bars.length || analysis) return;
    let current = true;
    void invoke<ChartAnalysis>("chart_analysis", { bars, period: loaded.period, rules, divergence: prefs.divergence })
      .then((result) => { if (current) { setComputed({ bars, result, rules, divergence: prefs.divergence, period: loaded.period }); setAnalysisError(""); } })
      .catch((reason: unknown) => { if (current) setAnalysisError(String(reason)); });
    return () => { current = false; };
  }, [active, showAnalysis, bars, loaded, rules, prefs.divergence, analysis]);

  useEffect(() => {
    if (!active || !chartSound || !allowObserve || !loaded || !analysis || loaded.instrumentKey !== instrumentKey || loaded.requestedAdjust !== loaded.actualAdjust) return;
    const latest = bars[bars.length - 1]?.tradingDate;
    if (!latest) return;
    void invoke("signal_chart_observe", { input: {
      instrumentKey, period: loaded.period, timezone: loaded.timezone, source: loaded.sourceLabel, latest,
      requestedAdjust: loaded.requestedAdjust, actualAdjust: loaded.actualAdjust, signals: analysis.signals, rules,
    } }).catch((reason: unknown) => setAnalysisError(String(reason)));
  }, [active, chartSound, allowObserve, instrumentKey, analysis, loaded, bars, rules]);

  useEffect(() => {
    if (!instrumentKey) return;
    let current = true;
    void invoke<Drawing[]>("chart_drawings", { instrumentKey }).then((drawings) => {
      if (current) setSaved({ key: instrumentKey, drawings });
    }).catch((reason: unknown) => { if (current) setError(String(reason)); });
    return () => { current = false; };
  }, [instrumentKey]);

  useEffect(() => {
    layer.setData({ bars, analysis, studies, drawings: scopedDrawings, focus: focus ?? null });
  }, [layer, bars, analysis, studies, scopedDrawings, focus, chartSeq]);

  const focusTime = focus?.time;
  const focusVisible = Boolean(active && analysis && focusTime && bars.some((bar) => bar.tradingDate === focusTime));
  useEffect(() => {
    if (!focusVisible || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    layer.flash();
    const timer = window.setInterval(() => layer.repaint(), 90);
    const end = window.setTimeout(() => { window.clearInterval(timer); layer.repaint(); }, 1500);
    return () => { window.clearInterval(timer); window.clearTimeout(end); };
  }, [layer, focusVisible, focusTime, focus?.id]);

  const seriesRef = useRef(new Map<string, ISeriesApi<"Line">>());
  useEffect(() => {
    const chart = chartRef.current;
    const volume = volumeRef.current;
    if (!chart || !volume) return;
    for (const series of seriesRef.current.values()) chart.removeSeries(series);
    seriesRef.current.clear();
    const showVolume = studies.includes("volume");
    volume.applyOptions({ visible: showVolume });
    volume.moveToPane(showVolume ? 1 : 0);
    let nextPane = showVolume ? 2 : 1;
    const add = (key: string, values: (number | null)[], pane: number, index: number) => {
      const data = times.flatMap((time, i) => {
        const value = values[i];
        return typeof value === "number" && Number.isFinite(value) ? [{ time, value }] : [];
      });
      if (!data.length) return false;
      const series = chart.addSeries(LineSeries, {
        color: chartColors[index % chartColors.length], lineWidth: 1, title: pane || key === "ma60" || (key === "ma20" && focus?.massEnd) ? key.toUpperCase() : "",
        lastValueVisible: pane > 0, priceLineVisible: false, crosshairMarkerVisible: false,
      }, pane);
      series.setData(data);
      seriesRef.current.set(`${pane}|${key}`, series);
      return true;
    };
    const used = new Set<string>();
    for (const [study, keys] of Object.entries(overlays)) {
      if (!studies.includes(study)) continue;
      for (const [i, key] of keys.entries()) {
        if (used.has(key)) continue;
        const values = analysis?.lines[key];
        if (values && add(key, values, 0, i)) used.add(key);
      }
    }
    for (const [study, keys] of Object.entries(panes)) {
      if (!studies.includes(study)) continue;
      let added = false;
      for (const [i, key] of keys.entries()) {
        const values = analysis?.lines[key];
        if (values && add(key, values, nextPane, i)) added = true;
      }
      if (added) nextPane += 1;
    }
    const panesList = chart.panes();
    panesList[0]?.setStretchFactor(4);
    panesList.slice(1).forEach((pane) => pane.setStretchFactor(1));
    return () => {
      if (chartRef.current === chart) for (const series of seriesRef.current.values()) chart.removeSeries(series);
      seriesRef.current.clear();
    };
  }, [chartRef, volumeRef, analysis, studies, times, chartSeq, focus?.massEnd]);

  const showLimits = studies.includes("limit");
  useEffect(() => {
    const candle = candleRef.current;
    if (!candle || !showLimits || loaded?.instrumentKey !== instrumentKey || loaded?.period !== period) return;
    const limits = currentPriceLimits(bars, period, instrumentKey, stockName);
    if (!limits) return;
    const caption = `昨收 ${limits.previousClose.toFixed(2)} · ${Math.round(limits.rate * 100)}%`;
    const up = candle.createPriceLine({ price: limits.up, color: "#c82534", title: `涨停 · ${caption}`, lineStyle: LineStyle.Dashed });
    const down = candle.createPriceLine({ price: limits.down, color: "#077b52", title: `跌停 · ${caption}`, lineStyle: LineStyle.Dashed });
    return () => {
      if (candleRef.current === candle) {
        candle.removePriceLine(up);
        candle.removePriceLine(down);
      }
    };
  }, [candleRef, showLimits, loaded?.instrumentKey, loaded?.period, instrumentKey, stockName, period, bars]);

  function setToolMode(option: Tool) {
    currentDraft.current = [];
    setAnchorCount(0);
    setTool(option);
    layer.setDraft(option, []);
  }

  useEffect(() => {
    currentDraft.current = [];
    setAnchorCount(0);
    setTool("cursor");
    setSavedOpen(false);
    setError("");
    layer.setDraft("cursor", []);
  }, [scope, layer]);

  const save = async (kind: Tool, anchors: Anchor[], prior?: Drawing, recordUndo = true) => {
    if (!instrumentKey) return;
    const key = instrumentKey;
    setBusy(true);
    setError("");
    try {
      const drawing = await invoke<Drawing>("chart_save_drawing", { instrumentKey: key, period, tool: kind, anchors, id: prior?.id ?? null });
      if (instrumentRef.current !== key) return;
      setSaved((value) => ({ key, drawings: [drawing, ...(value?.key === key ? value.drawings.filter((d) => d.id !== drawing.id) : [])] }));
      if (recordUndo) setUndoEntries((entries) => [...entries.slice(-49), { scope, drawing, anchors: prior?.anchors }]);
    } catch (reason: unknown) {
      if (instrumentRef.current === key) setError(String(reason));
    } finally { setBusy(false); }
  };

  const remove = async (id?: number) => {
    const key = instrumentKey;
    if (!key) return false;
    setBusy(true);
    setError("");
    try {
      await invoke("chart_delete_drawings", { instrumentKey: key, id: id ?? null });
      if (instrumentRef.current === key) {
        setSaved((value) => value?.key === key ? { key, drawings: id === undefined ? [] : value.drawings.filter((row) => row.id !== id) } : value);
        setUndoEntries((entries) => entries.filter((entry) => id === undefined ? !entry.scope.startsWith(`${key}|`) : entry.drawing.id !== id));
      }
      return true;
    } catch (reason: unknown) {
      if (instrumentRef.current === key) setError(String(reason));
      return false;
    } finally { setBusy(false); }
  };

  const undoEntry = [...undoEntries].reverse().find((entry) => entry.scope === scope);
  const undo = () => {
    if (busy || !undoEntry) return;
    if (undoEntry.anchors) {
      void save(undoEntry.drawing.tool, undoEntry.anchors, undoEntry.drawing, false);
      setUndoEntries((entries) => entries.filter((entry) => entry !== undoEntry));
    } else {
      void remove(undoEntry.drawing.id);
    }
  };

  const onChartClick = useEffectEvent((event: MouseEvent) => {
    if (tool === "cursor" || busy || event.button !== 0) return;
    const chart = chartRef.current;
    const bounds = hostRef.current?.getBoundingClientRect();
    if (!chart || !bounds) return;
    const x = event.clientX - bounds.left;
    const y = event.clientY - bounds.top;
    if (x < 0 || x >= chart.timeScale().width() || y < 0 || y >= chart.panes()[0].getHeight()) return;
    const coordinateTime = chart.timeScale().coordinateToTime(x);
    const time = chartTimeToBarKey(coordinateTime, loaded?.barTimeFormat === "datetime");
    const price = candleRef.current?.coordinateToPrice(y);
    if (!time || !price || price <= 0) return;
    const wave = tool === "predict3" || tool === "impulse5";
    const candle = bars.find((bar) => bar.tradingDate === time);
    const anchor = { time, price: wave && candle ? candle.close : price };
    const next = [...currentDraft.current, anchor];
    if (wave && currentDraft.current.length && time <= currentDraft.current[currentDraft.current.length - 1].time) return;
    if (next.length < drawingTools[tool][1]) {
      currentDraft.current = next;
      setAnchorCount(next.length);
      layer.setDraft(tool, next);
    } else {
      void save(tool, next);
      setToolMode("cursor");
    }
  });
  const onCrosshair = useEffectEvent((event: MouseEventParams<Time>) => {
    if (tool === "cursor" || !currentDraft.current.length) return;
    const time = event.time !== undefined ? chartTimeToBarKey(event.time, loaded?.barTimeFormat === "datetime") : null;
    const price = event.point && event.paneIndex === 0 ? candleRef.current?.coordinateToPrice(event.point.y) : null;
    layer.setDraft(tool, time && price ? [...currentDraft.current, { time, price }] : currentDraft.current);
  });
  const handleKeys = useEffectEvent((event: KeyboardEvent) => {
    if (event.key === "Escape" && tool !== "cursor") setToolMode("cursor");
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "z" && !(event.target instanceof HTMLElement && event.target.matches("input,textarea,[contenteditable]"))) {
      event.preventDefault();
      if (currentDraft.current.length) {
        const anchors = currentDraft.current.slice(0, -1);
        currentDraft.current = anchors;
        setAnchorCount(anchors.length);
        layer.setDraft(tool, anchors);
      } else undo();
    }
  });
  const trackDrag = useEffectEvent((event: PointerEvent) => {
    if (tool !== "cursor" || busy || event.button !== 0) return;
    const host = hostRef.current;
    const chart = chartRef.current;
    if (!host || !chart) return;
    const rect = host.getBoundingClientRect();
    const point = { x: event.clientX - rect.left, y: event.clientY - rect.top };
    for (const drawing of scopedDrawings) {
      if (drawing.tool !== "impulse5" && drawing.tool !== "predict3") continue;
      const index = drawing.anchors.findIndex((anchor) => {
        const p = layer.pixel(anchor);
        return p && Math.hypot(p.x - point.x, p.y - point.y) < 12;
      });
      if (index < 0) continue;
      event.preventDefault();
      event.stopPropagation();
      host.setPointerCapture(event.pointerId);
      const move = (pointer: PointerEvent) => {
        const time = chart.timeScale().coordinateToTime(pointer.clientX - rect.left);
        const key = time === null ? null : chartTimeToBarKey(time, loaded?.barTimeFormat === "datetime");
        const row = bars.find((bar) => bar.tradingDate === key);
        if (!row || (index > 0 && row.tradingDate <= drawing.anchors[index - 1].time) || (index + 1 < drawing.anchors.length && row.tradingDate >= drawing.anchors[index + 1].time)) return null;
        return drawing.anchors.map((anchor, i) => i === index ? { time: row.tradingDate, price: row.close } : anchor);
      };
      const preview = (pointer: PointerEvent) => {
        const anchors = move(pointer);
        if (anchors) layer.setDraft(drawing.tool, anchors);
      };
      const finish = (pointer: PointerEvent) => {
        host.removeEventListener("pointermove", preview);
        host.removeEventListener("pointerup", finish);
        host.removeEventListener("pointercancel", finish);
        if (host.hasPointerCapture(pointer.pointerId)) host.releasePointerCapture(pointer.pointerId);
        layer.setDraft("cursor", []);
        const anchors = pointer.type === "pointerup" ? move(pointer) : null;
        if (anchors && (anchors[index].time !== drawing.anchors[index].time || anchors[index].price !== drawing.anchors[index].price)) void save(drawing.tool, anchors, drawing);
      };
      host.addEventListener("pointermove", preview);
      host.addEventListener("pointerup", finish);
      host.addEventListener("pointercancel", finish);
      break;
    }
  });
  useEffect(() => {
    const chart = chartRef.current;
    const host = hostRef.current;
    if (!chart || !host || !active) return;
    const click = (event: MouseEvent) => onChartClick(event);
    const crosshair = (event: MouseEventParams<Time>) => onCrosshair(event);
    const keys = (event: KeyboardEvent) => handleKeys(event);
    const drag = (event: PointerEvent) => trackDrag(event);
    host.addEventListener("click", click);
    chart.subscribeCrosshairMove(crosshair);
    host.addEventListener("pointerdown", drag, true);
    window.addEventListener("keydown", keys);
    return () => {
      if (chartRef.current === chart) {
        chart.unsubscribeCrosshairMove(crosshair);
      }
      host.removeEventListener("click", click);
      host.removeEventListener("pointerdown", drag, true);
      window.removeEventListener("keydown", keys);
    };
  }, [chartRef, hostRef, active]);

  useEffect(() => {
    chartRef.current?.applyOptions({ handleScroll: { pressedMouseMove: tool === "cursor" } });
  }, [chartRef, tool]);

  return {
    prefs, studies, analysis, analysisError, showAnalysis, savedOpen, setSavedOpen, drawings, scopedDrawings, tool, setToolMode,
    anchorCount, error, busy, remove, undo, canUndo: Boolean(undoEntry),
    toggleCollapsed: () => setPrefs((p) => ({ ...p, collapsed: !p.collapsed })),
    toggleStudy: (key: string) => setPrefs((p) => ({ ...p, studies: p.studies.includes(key) ? p.studies.filter((study) => study !== key) : [...p.studies, key] })),
    setDivergence: (divergence: string) => setPrefs((p) => ({ ...p, divergence })),
  };
}
