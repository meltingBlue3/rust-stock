import type { CanvasRenderingTarget2D } from "fancy-canvas";
import type { ISeriesPrimitive, SeriesAttachedParameter, Time } from "lightweight-charts";
import { barKeyToChartTime, formatSignedPercent, formatVolumeAxis } from "../kline.ts";
import { signalColors, signalLabels, type Anchor, type ChartAnalysis, type ChartHighlight, type Drawing, type Tool } from "../chartStudies.ts";
import type { DailyBar } from "../types.ts";

type Pixel = { x: number; y: number };
type Bin = { buy: number; sell: number };
type Profile = { low: number; step: number; bins: Bin[]; poc: number; vah: number; val: number };
const fibLevels = [0, 0.236, 0.382, 0.5, 0.618, 0.786, 1];
const colors = ["#1756a5", "#d97706", "#0e6973", "#7c3aed", "#077b52", "#c82534"];

export function volumeProfile(bars: readonly DailyBar[], bottom?: number, top?: number, chips = false): Profile | null {
  if (!bars.length) return null;
  const low = bottom ?? bars.reduce((price, bar) => Math.min(price, bar.low), Infinity);
  const high = top ?? bars.reduce((price, bar) => Math.max(price, bar.high), -Infinity);
  const count = 24;
  const step = (high - low) / count;
  if (step <= 0) return null;
  const bins: Bin[] = Array.from({ length: count }, () => ({ buy: 0, sell: 0 }));
  const index = (price: number) => Math.max(0, Math.min(count - 1, Math.floor((price - low) / step)));
  for (const bar of bars) {
    if (bar.high < low || bar.low > high || bar.volume <= 0) continue;
    const side = bar.close >= bar.open ? "buy" : "sell";
    if (bar.low >= bar.high) { bins[index(bar.close)][side] += bar.volume; continue; }
    const avg = bar.amount / bar.volume;
    const center = avg >= bar.low && avg <= bar.high ? avg : (bar.open + bar.high + bar.low + bar.close) / 4;
    for (let i = index(bar.low); i <= index(bar.high); i++) {
      const binPrice = low + i * step;
      const overlap = Math.max(0, Math.min(bar.high, binPrice + step) - Math.max(bar.low, binPrice));
      const kernel = chips ? Math.max(0.15, 1.6 - Math.abs(binPrice + step / 2 - center) / (bar.high - bar.low) * 2.2) : 1;
      bins[i][side] += bar.volume * overlap / (bar.high - bar.low) * kernel;
    }
  }
  const weights = bins.map(({ buy, sell }) => buy + sell);
  const total = weights.reduce((a, b) => a + b, 0);
  if (total <= 0) return null;
  const poc = weights.indexOf(Math.max(...weights));
  let val = poc;
  let vah = poc;
  let included = weights[poc];
  while (included < 0.7 * total && (val > 0 || vah < count - 1)) {
    if ((weights[val - 1] ?? -1) > (weights[vah + 1] ?? -1)) included += weights[--val];
    else included += weights[++vah];
  }
  return { low, step, bins, poc, vah, val };
}

function line(ctx: CanvasRenderingContext2D, a: Pixel, b: Pixel, color: string, dash: number[] = [], width = 1.2) {
  if (![a.x, a.y, b.x, b.y].every(Number.isFinite)) return;
  ctx.beginPath(); ctx.strokeStyle = color; ctx.lineWidth = width; ctx.setLineDash(dash);
  ctx.moveTo(a.x, a.y); ctx.lineTo(b.x, b.y); ctx.stroke(); ctx.setLineDash([]);
}

function text(ctx: CanvasRenderingContext2D, value: string, x: number, y: number, foreground: string, background?: string) {
  const width = ctx.measureText(value).width + 10;
  if (background) {
    ctx.fillStyle = background;
    ctx.beginPath(); ctx.roundRect(x - width / 2, y - 8, width, 16, 4); ctx.fill();
  }
  ctx.fillStyle = foreground; ctx.fillText(value, x, y);
}

export class ChartDrawingLayer implements ISeriesPrimitive<Time> {
  private attachedTo: SeriesAttachedParameter<Time> | null = null;
  private data = { bars: [] as DailyBar[], analysis: null as ChartAnalysis | null, studies: [] as string[], drawings: [] as Drawing[], focus: null as ChartHighlight | null };
  private draft: { tool: Tool; anchors: Anchor[] } | null = null;
  private profileCache = new Map<string, Profile | null>();
  private index = new Map<string, number>();
  private pulseStarted = 0;
  private view = { renderer: () => ({ draw: (target: CanvasRenderingTarget2D) => this.draw(target) }), zOrder: () => "normal" as const };

  attached(params: SeriesAttachedParameter<Time>) { this.attachedTo = params; }
  detached() { this.attachedTo = null; }
  paneViews() { return [this.view]; }
  setData(data: typeof this.data) {
    if (this.data.bars !== data.bars) {
      this.profileCache.clear();
      this.index = new Map(data.bars.map((bar, i) => [bar.tradingDate, i]));
    }
    if (this.data.drawings !== data.drawings && this.profileCache.size > 120) this.profileCache.clear();
    this.data = data;
    this.attachedTo?.requestUpdate();
  }
  setDraft(tool: Tool, anchors: Anchor[]) {
    this.draft = tool === "cursor" ? null : { tool, anchors };
    this.attachedTo?.requestUpdate();
  }
  flash() {
    this.pulseStarted = performance.now();
    this.repaint();
  }
  repaint() { this.attachedTo?.requestUpdate(); }
  pixel(anchor: Anchor): Pixel | null {
    const time = barKeyToChartTime(anchor.time);
    const axis = this.attachedTo;
    if (!axis || time === null) return null;
    const x = axis.chart.timeScale().timeToCoordinate(time as Time);
    const y = axis.series.priceToCoordinate(anchor.price);
    return x === null || y === null ? null : { x, y };
  }
  private draw(target: CanvasRenderingTarget2D) {
    target.useMediaCoordinateSpace(({ context: ctx, mediaSize: { width, height } }) => {
      const { bars, studies, drawings, analysis, focus } = this.data;
      const axis = this.attachedTo;
      if (!axis || !bars.length) return;
      const range = axis.chart.timeScale().getVisibleLogicalRange();
      if (!range) return;
      const start = Math.max(0, Math.floor(range.from));
      const end = Math.min(bars.length - 1, Math.ceil(range.to));
      const visible = bars.slice(start, end + 1);
      const priceY = (price: number) => axis.series.priceToCoordinate(price) ?? NaN;
      const barPoint = (i: number, price = bars[i].close) => this.pixel({ time: bars[i].tradingDate, price });
      ctx.save();
      ctx.font = "11px Cascadia Mono, Microsoft YaHei, monospace";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      for (const [study, opacity] of [["vpvr", 1], ["chip", 0.8]] as const) {
        if (!studies.includes(study)) continue;
        const cacheKey = study === "chip" ? "chip" : `vpvr|${start}|${end}`;
        if (!this.profileCache.has(cacheKey)) {
          if (this.profileCache.size > 120) this.profileCache.clear();
          this.profileCache.set(cacheKey, volumeProfile(study === "chip" ? bars : visible, undefined, undefined, study === "chip"));
        }
        const profile = this.profileCache.get(cacheKey);
        if (profile) this.drawProfile(ctx, profile, priceY, study === "chip" ? width * 0.74 : 0, width - 5, width * 0.21, false, opacity, study === "chip");
      }
      if (analysis) {
        const spacing = Math.max(2, axis.chart.timeScale().options().barSpacing);
        for (let i = start; i <= end; i++) {
          const smi = studies.includes("smi") ? analysis.smiZone[i] : 0;
          const mass = studies.includes("mass") && (focus?.massEnd
            ? bars[i].tradingDate >= focus.time && bars[i].tradingDate <= focus.massEnd : analysis.massZone[i]);
          if (!smi && !mass) continue;
          const p = barPoint(i);
          if (!p) continue;
          if (smi) {
            ctx.fillStyle = smi > 0 ? "#077b5221" : "#c8253421";
            ctx.fillRect(p.x - spacing / 2, 0, spacing, height);
          }
          if (mass) {
            ctx.fillStyle = "#d977062c"; ctx.fillRect(p.x - spacing / 2, 0, spacing, height);
            if (focus?.massEnd && bars[i].tradingDate === focus.time) {
              line(ctx, { x: p.x, y: 0 }, { x: p.x, y: height }, "#b87512", [4, 4]);
              text(ctx, "MASS", p.x, 15, "#fff", "#ac6609");
            }
          }
        }
        const offsets = new Map<string, number>();
        const position = (i: number, buy: boolean, padding: number) => {
          const p = barPoint(i, buy ? bars[i].low : bars[i].high);
          if (!p) return null;
          const key = `${i}|${buy}`;
          const offset = offsets.get(key) ?? 0;
          offsets.set(key, offset + 1);
          return { x: p.x, y: p.y + (buy ? 1 : -1) * (padding + offset * 16) };
        };
        const plotSignal = (signal: ChartAnalysis["signals"][number], highlight: boolean) => {
          const i = this.index.get(signal.time);
          if (i === undefined || i < start || i > end) return;
          const buy = signal.kind.endsWith("buy");
          const p = position(i, buy, 14);
          if (!p) return;
          const label = signal.maximum ? `${buy ? "买" : "卖"} ${signal.score}/${signal.maximum}` : signalLabels[signal.kind];
          if (highlight) {
            let y = Math.max(14, Math.min(height - 14, p.y));
            const w = ctx.measureText(label).width / 2 + 8;
            const elapsed = performance.now() - this.pulseStarted;
            ctx.strokeStyle = "#d97706";
            ctx.lineWidth = elapsed < 1400 ? 2.5 + Math.sin(elapsed / 85) * 1.1 : 2.5;
            ctx.beginPath(); ctx.roundRect(p.x - w, y - 11, w * 2, 22, 7); ctx.stroke();
            p.y = y;
          }
          const arrowY = p.y + (buy ? -9 : 9);
          ctx.fillStyle = signalColors[signal.kind];
          ctx.beginPath(); ctx.moveTo(p.x - 4, arrowY); ctx.lineTo(p.x + 4, arrowY);
          ctx.lineTo(p.x, arrowY + (buy ? -6 : 6)); ctx.closePath(); ctx.fill();
          text(ctx, label, p.x, p.y, "#fff", signalColors[signal.kind]);
        };
        let focusRendered = false;
        for (const signal of analysis.signals) {
          if (!studies.includes(signal.kind.startsWith("tema") ? "tema" : "signal")) continue;
          const selected = focus?.signal?.time === signal.time && focus.signal.kind === signal.kind;
          if (selected) focusRendered = true;
          plotSignal(selected ? focus.signal! : signal, selected);
        }
        if (focus?.signal && !focusRendered) plotSignal(focus.signal, true);
        for (const item of analysis.annotations) {
          if (item.index < start || item.index > end || !studies.includes(item.study)) continue;
          const p = position(item.index, item.bullish, 11);
          if (!p) continue;
          const color = item.state === "invalid" ? "#64748b" : item.bullish ? "#c82534" : "#077b52";
          if (item.from !== null && bars[item.from]) {
            const other = barPoint(item.from, item.bullish ? bars[item.from].low : bars[item.from].high);
            if (other) line(ctx, other, p, color, [4, 4]);
          }
          const reversal = ["rsiSwing", "falseBreak", "exhaustion", "double"].includes(item.study);
          if (reversal) {
            ctx.beginPath(); ctx.arc(p.x, p.y, 7, 0, Math.PI * 2); ctx.strokeStyle = color; ctx.lineWidth = 1.1;
            if (item.state === "warning") { ctx.fillStyle = "#fff"; ctx.fill(); ctx.stroke(); }
            else { ctx.fillStyle = color; ctx.fill(); }
            text(ctx, item.state === "warning" ? "预" : item.state === "invalid" ? "失" : "确", p.x, p.y, item.state === "warning" ? color : "#fff");
          } else {
            text(ctx, item.label, p.x, p.y, color, "#ffffffdc");
          }
        }
      }
      for (const drawing of drawings) this.drawTool(ctx, drawing, width, height, priceY);
      if (this.draft) this.drawTool(ctx, this.draft, width, height, priceY);
      ctx.restore();
    });
  }

  private drawProfile(ctx: CanvasRenderingContext2D, data: Profile, priceY: (price: number) => number, left: number, right: number, maxWidth: number, split: boolean, opacity = 1, chip = false) {
    const maximum = Math.max(...data.bins.map(({ buy, sell }) => buy + sell));
    for (const [i, bin] of data.bins.entries()) {
      const high = priceY(data.low + (i + 1) * data.step);
      const low = priceY(data.low + i * data.step);
      const buy = bin.buy / maximum * maxWidth;
      const sell = bin.sell / maximum * maxWidth;
      if (!Number.isFinite(high) || !Number.isFinite(low)) continue;
      const barHeight = Math.max(1, low - high - 1);
      ctx.globalAlpha = opacity * (split && (i < data.val || i > data.vah) ? 0.27 : 0.70);
      ctx.fillStyle = split ? "#c82534" : chip ? "#19a483" : "#7cb2e8";
      ctx.fillRect(right - buy - sell, high, split ? buy : buy + sell, barHeight);
      if (split) { ctx.fillStyle = "#077b52"; ctx.fillRect(right - sell, high, sell, barHeight); }
      ctx.globalAlpha = 1;
    }
    const price = (i: number) => priceY(data.low + i * data.step);
    const poc = price(data.poc + 0.5);
    const color = split ? "#c026d3" : chip ? "#0e6973" : "#d97706";
    line(ctx, { x: left, y: poc }, { x: right, y: poc }, color, [6, 3]);
    text(ctx, chip ? "筹码峰" : "POC", right - 22, poc - 8, color, "#ffffffcc");
    if (split) for (const [index, label] of [[data.val, "VAL"], [data.vah + 1, "VAH"]] as const) {
      const y = price(index);
      line(ctx, { x: left, y }, { x: right, y }, "#0891b2", [4, 3]);
      text(ctx, label, right - 21, y - 7, "#0891b2", "#ffffffcc");
    }
  }

  private drawTool(ctx: CanvasRenderingContext2D, drawing: { tool: Tool; anchors: Anchor[] }, width: number, height: number, priceY: (price: number) => number) {
    const points = drawing.anchors.map((anchor) => this.pixel(anchor));
    if (points.some((point) => point === null)) return;
    const [a, b, c] = points as Pixel[];
    const [first, second, third] = drawing.anchors;
    const { tool } = drawing;
    if (!a) return;
    const hLine = (y: number, start = 0, end = width, color = "#1756a5", dash: number[] = []) => line(ctx, { x: start, y }, { x: end, y }, color, dash);
    const extend = (start: Pixel, end: Pixel, color = "#1756a5", dash: number[] = []) => {
      if (start.x === end.x) { line(ctx, start, { x: start.x, y: end.y >= start.y ? height : 0 }, color, dash); return; }
      const edge = end.x >= start.x ? width : 0;
      const y = start.y + (edge - start.x) * (end.y - start.y) / (end.x - start.x);
      line(ctx, start, { x: edge, y }, color, dash);
    };
    if (tool === "horizontal" || tool === "cross") hLine(a.y, 0, width, "#1756a5", [5, 4]);
    if (tool === "vertical" || tool === "cross") line(ctx, { x: a.x, y: 0 }, { x: a.x, y: height }, "#1756a5", [5, 4]);
    if (b && second) {
      const left = Math.min(a.x, b.x);
      const right = Math.max(a.x, b.x);
      const top = Math.min(a.y, b.y);
      const bottom = Math.max(a.y, b.y);
      switch (tool) {
        case "trend": line(ctx, a, b, colors[0]); break;
        case "ray": extend(a, b); break;
        case "measure": {
          ctx.fillStyle = "#dceeff55"; ctx.fillRect(left, top, right - left, bottom - top);
          ctx.strokeStyle = "#1756a5"; ctx.lineWidth = 1; ctx.strokeRect(left, top, right - left, bottom - top);
          const from = this.index.get(first.time);
          const to = this.index.get(second.time);
          if (from !== undefined && to !== undefined) {
            const rows = this.data.bars.slice(Math.min(from, to), Math.max(from, to) + 1);
            const lowPrice = Math.min(first.price, second.price);
            const highPrice = Math.max(first.price, second.price);
            const cacheKey = `measure|${from}|${to}|${lowPrice}|${highPrice}`;
            const draft = drawing === this.draft;
            if (!draft && !this.profileCache.has(cacheKey)) this.profileCache.set(cacheKey, volumeProfile(rows, lowPrice, highPrice));
            const profile = draft ? volumeProfile(rows, lowPrice, highPrice) : this.profileCache.get(cacheKey);
            if (right - left > 28 && profile) this.drawProfile(ctx, profile, priceY, left, right, (right - left) * 0.58, true);
            const diff = second.price - first.price;
            const label = `${formatSignedPercent(diff / first.price * 100, 2)} · ${diff.toFixed(4)} · ${rows.length} 根 · 量 ${formatVolumeAxis(rows.reduce((sum, bar) => sum + bar.volume, 0))}`;
            text(ctx, label, Math.min(width - 130, Math.max(130, (left + right) / 2)), Math.max(21, top - 12), "#1756a5", "#eaf3ff");
          }
          break;
        }
        case "retracement":
        case "extension": {
          const base = tool === "extension" ? third?.price : second.price;
          if (base === undefined) break;
          const levels = tool === "extension" ? [0, 0.618, 1, 1.272, 1.618, 2.618] : fibLevels;
          const span = tool === "extension" ? second.price - first.price : first.price - second.price;
          for (const [i, fraction] of levels.entries()) {
            const y = priceY(base + span * fraction);
            hLine(y, left, Math.max(right, c?.x ?? right) + 30, colors[i % colors.length], [3, 3]);
            text(ctx, fraction.toFixed(3), left + 21, y - 7, colors[i % colors.length], "#ffffffdb");
          }
          break;
        }
        case "channel": {
          if (!c) break;
          const slope = (b.y - a.y) / (b.x - a.x || 1);
          const offset = c.y - (a.y + (c.x - a.x) * slope);
          for (const [i, ratio] of [0, 0.382, 0.618, 1, 1.618].entries()) extend({ x: a.x, y: a.y + offset * ratio }, { x: b.x, y: b.y + offset * ratio }, colors[i], [5, 3]);
          break;
        }
        case "circle": {
          const r = Math.hypot(b.x - a.x, b.y - a.y);
          for (const [i, fraction] of [0.382, 0.618, 1, 1.618].entries()) {
            ctx.beginPath(); ctx.strokeStyle = colors[i]; ctx.lineWidth = 1; ctx.arc(a.x, a.y, r * fraction, 0, 2 * Math.PI); ctx.stroke();
          }
          break;
        }
        case "long":
        case "short": {
          const target = tool === "long" ? Math.max(second.price, 2 * first.price - second.price) : Math.min(second.price, 2 * first.price - second.price);
          const stop = 2 * first.price - target;
          const targetY = priceY(target);
          const stopY = priceY(stop);
          ctx.fillStyle = "#c8253433"; ctx.fillRect(left, Math.min(targetY, a.y), Math.max(20, right - left), Math.abs(targetY - a.y));
          ctx.fillStyle = "#077b5233"; ctx.fillRect(left, Math.min(stopY, a.y), Math.max(20, right - left), Math.abs(stopY - a.y));
          hLine(a.y, left, right, colors[0]);
          text(ctx, `目标 ${target.toFixed(4)}`, (left + right) / 2, targetY - 7, colors[5], "#fff");
          text(ctx, `止损 ${stop.toFixed(4)}`, (left + right) / 2, stopY + 7, colors[4], "#fff");
          break;
        }
        case "forecast":
          line(ctx, a, b, colors[0]);
          if (c) {
            line(ctx, b, c, colors[1], [6, 3]);
            text(ctx, formatSignedPercent((drawing.anchors[2].price / second.price - 1) * 100, 2), c.x, c.y - 10, colors[1], "#fff");
          }
          break;
        case "gann":
          for (const [i, ratio] of [0.25, 0.5, 1, 2, 4].entries()) extend(a, { x: b.x, y: a.y + (b.y - a.y) * ratio }, colors[i], i === 2 ? [] : [4, 3]);
          break;
        case "predict3":
        case "impulse5": {
          const wave = points as Pixel[];
          for (let i = 1; i < wave.length; i++) line(ctx, wave[i - 1], wave[i], "#7c3aed", [], 2);
          if (tool === "predict3" && wave.length === 4) {
            const [p0, p1, , p3] = wave;
            const dx = (p3.x - p0.x) / 3;
            const projected4 = { x: p3.x + dx, y: p3.y + (wave[2]!.y - p3.y) * 0.382 };
            const projected5 = { x: projected4.x + dx, y: projected4.y + (p1.y - p0.y) * 0.618 };
            line(ctx, p3, projected4, "#7c3aed94", [6, 4], 2);
            line(ctx, projected4, projected5, "#7c3aed94", [6, 4], 2);
            text(ctx, "4?", projected4.x, projected4.y + 13, colors[3], "#ede9fe");
            text(ctx, "5?", projected5.x, projected5.y - 13, colors[3], "#ede9fe");
          }
          if (tool === "impulse5" && wave.length === 6) {
            const [p0, p1, p2, p3, p4, p5] = wave;
            for (const ratio of [0.382, 0.5, 0.618]) {
              const y = p5.y + (p0.y - p5.y) * ratio;
              hLine(y, Math.min(p3.x, p5.x), Math.max(p3.x, p5.x) + 35, "#d97706", [3, 3]);
            }
            const slope = (p4.y - p2.y) / (p4.x - p2.x || 1);
            extend(p2, p4, "#818cf8", [5, 4]);
            extend(p1, { x: p4.x, y: p1.y + (p4.x - p1.x) * slope }, "#818cf8", [5, 4]);
          }
          wave.forEach((p, i) => text(ctx, String(i), p.x, p.y - 13, colors[3], "#ede9fe"));
          break;
        }
        default: break;
      }
    }
    for (const p of points as Pixel[]) {
      ctx.beginPath(); ctx.arc(p.x, p.y, 3, 0, 2 * Math.PI); ctx.fillStyle = "#fff"; ctx.fill(); ctx.strokeStyle = "#1756a5"; ctx.stroke();
    }
  }
}
