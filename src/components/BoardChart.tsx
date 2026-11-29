import { useEffect, useRef, useState } from "react";
import { decimal } from "../marketBoard.ts";

export type TrendSeries = {
  label: string;
  color: string;
  values: (number | null)[];
  axis?: "right";
  muted?: boolean;
  dash?: boolean;
  bars?: boolean;
};

const TOP = 17;
const BOTTOM = 26;
const LEFT = 57;
const RIGHT = 14;
const DUAL_RIGHT = 42;

function plotRange(series: TrendSeries[], axis: TrendSeries["axis"], signed: boolean) {
  let min = 0;
  let max = 0;
  for (const line of series) {
    if (line.axis !== axis) continue;
    for (const value of line.values) {
      if (value === null) continue;
      min = Math.min(min, value);
      max = Math.max(max, value);
    }
  }
  if (signed) {
    const extent = Math.max(Math.abs(min), max, 1);
    return { min: -extent, max: extent };
  }
  return { min, max: max > min ? max : min + 1 };
}

export function BoardChart({ labels, lines, title, unit, cursor, onSelect, signed = false, dividerBefore }: {
  labels: string[];
  lines: TrendSeries[];
  title: string;
  unit: string;
  cursor?: number;
  onSelect?: (index: number) => void;
  signed?: boolean;
  dividerBefore?: number;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [hover, setHover] = useState<number | null>(null);
  const rightPadding = lines.some((line) => line.axis === "right") ? DUAL_RIGHT : RIGHT;
  const last = labels.length - 1;
  const hasBars = lines.some((line) => line.bars);
  const point = hover !== null && hover <= last ? hover : cursor;

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const range = plotRange(lines, undefined, signed);
    const rightRange = plotRange(lines, "right", signed);

    const draw = () => {
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      if (width <= LEFT + rightPadding || height <= TOP + BOTTOM) return;
      const dpr = window.devicePixelRatio || 1;
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      const right = width - rightPadding;
      const bottom = height - BOTTOM;
      const x = (i: number) => hasBars ? LEFT + (right - LEFT) * (i + .5) / labels.length : last > 0 ? LEFT + (right - LEFT) * i / last : (LEFT + right) / 2;
      const y = (value: number, bounds = range) => bottom - (value - bounds.min) / (bounds.max - bounds.min) * (bottom - TOP);
      const ticks = new Set(Array.from({ length: Math.min(5, labels.length) }, (_, i) =>
        Math.round(i * last / Math.max(1, Math.min(4, last)))));

      ctx.font = "11px Consolas, monospace";
      ctx.fillStyle = "#566b82";
      const gridSteps = signed ? 4 : 3;
      for (let i = 0; i <= gridSteps; i++) {
        const fraction = i / gridSteps;
        const level = bottom - fraction * (bottom - TOP);
        ctx.strokeStyle = signed && i === 2 ? "#a6b5c6" : "#e2eaf3";
        ctx.beginPath();
        ctx.moveTo(LEFT, level);
        ctx.lineTo(right, level);
        ctx.stroke();
        ctx.textAlign = "right";
        ctx.fillText(axisLabel(range.min + fraction * (range.max - range.min)), LEFT - 8, level + 4);
        if (rightPadding === DUAL_RIGHT) {
          ctx.textAlign = "left";
          ctx.fillText(axisLabel(rightRange.min + fraction * (rightRange.max - rightRange.min)), right + 6, level + 4);
        }
      }
      for (const i of ticks) {
        ctx.textAlign = hasBars || last === 0 ? "center" : i === 0 ? "left" : i === last ? "right" : "center";
        ctx.fillText(labels[i], x(i), bottom + 17);
      }
      if (dividerBefore && dividerBefore <= last) {
        const center = (x(dividerBefore - 1) + x(dividerBefore)) / 2;
        ctx.strokeStyle = "#a6b5c6";
        ctx.setLineDash([3, 3]);
        ctx.beginPath(); ctx.moveTo(center, TOP); ctx.lineTo(center, bottom); ctx.stroke();
        ctx.setLineDash([]);
      }

      for (const line of lines) {
        ctx.strokeStyle = ctx.fillStyle = line.color;
        ctx.globalAlpha = line.muted ? 0.22 : 1;
        ctx.lineWidth = line.muted ? 1.2 : 2;
        ctx.setLineDash(line.dash ? [5, 3] : []);
        const bounds = line.axis === "right" ? rightRange : range;
        if (line.bars) {
          const barWidth = Math.min(28, (right - LEFT) / Math.max(1, labels.length) * 0.58);
          ctx.globalAlpha = 0.34;
          line.values.forEach((value, i) => {
            if (value === null) return;
            const base = y(0, bounds);
            const top = y(value, bounds);
            ctx.fillRect(x(i) - barWidth / 2, Math.min(top, base), barWidth, Math.abs(top - base));
          });
          continue;
        }
        ctx.beginPath();
        let contiguous = false;
        const dots: [number, number][] = [];
        line.values.forEach((value, i) => {
          if (value === null) {
            contiguous = false;
            return;
          }
          const position: [number, number] = [x(i), y(value, bounds)];
          if (contiguous) ctx.lineTo(...position);
          else ctx.moveTo(...position);
          if ((!contiguous && line.values[i + 1] == null) || i === point) dots.push(position);
          contiguous = true;
        });
        ctx.stroke();
        ctx.setLineDash([]);
        for (const [px, py] of dots) {
          ctx.beginPath();
          ctx.arc(px, py, 3, 0, Math.PI * 2);
          ctx.fill();
        }
      }
      ctx.globalAlpha = 1;
      if (point !== undefined && point <= last) {
        ctx.lineWidth = 1;
        ctx.strokeStyle = "#7c92ac";
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(x(point), TOP);
        ctx.lineTo(x(point), bottom);
        ctx.stroke();
      }
    };
    draw();
    const observer = new ResizeObserver(draw);
    observer.observe(canvas);
    return () => observer.disconnect();
  }, [dividerBefore, hasBars, labels, lines, last, point, rightPadding, signed]);

  function pointAt(x: number, width: number) {
    const fraction = (x - LEFT) / Math.max(1, width - LEFT - rightPadding);
    return Math.max(0, Math.min(last, hasBars ? Math.floor(fraction * labels.length) : Math.round(fraction * last)));
  }

  if (!labels.length) return null;
  return (
    <div className="mb-chart">
      <canvas
        ref={canvasRef}
        aria-label={title}
        role="img"
        onPointerMove={(event) => {
          const rect = event.currentTarget.getBoundingClientRect();
          const index = pointAt(event.clientX - rect.left, rect.width);
          setHover(index);
          if (event.pointerType === "mouse" && event.buttons === 1) onSelect?.(index);
        }}
        onPointerLeave={() => setHover(null)}
        onClick={(event) => {
          const rect = event.currentTarget.getBoundingClientRect();
          onSelect?.(pointAt(event.clientX - rect.left, rect.width));
        }}
      />
      {hover !== null && hover <= last ? (
        <div className={hover > last / 2 ? "mb-chart-tip left" : "mb-chart-tip"} aria-hidden="true">
          <strong className="mono">{labels[hover]}</strong>
          {lines.filter((line) => !line.muted).map((line) => (
            <span key={line.label}><i style={{ background: line.color }} />{line.label}<b>{decimal(line.values[hover], unit)}</b></span>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function axisLabel(value: number) {
  if (Math.abs(value) >= 1_000_000) return (value / 1_000_000).toFixed(1) + "M";
  return Number(value.toFixed(Math.abs(value) < 10 ? 1 : 0)).toString();
}
