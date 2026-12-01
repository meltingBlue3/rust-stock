import { invoke } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { PRIMARY_PERIOD_OPTIONS, directionClass, formatPrice, formatSignedPercent } from "../kline.ts";
import type { PeriodCode } from "../types.ts";

type AuctionRow = { time: string; price: number; matched: number; unmatched: number; side: "buy" | "sell" | "balanced" };
type AuctionPage = {
  source: string; host: string | null; timezone: string; sessionDate: string; start: string; end: string;
  boundary: string | null; status: "before" | "live" | "closed" | "offDay"; rows: AuctionRow[];
  openingOnly: boolean;
};
type Props = {
  instrumentKey: string; market: string; active: boolean; decimals: number; previousClose: number | null; quoteDate?: string | null;
  onTimeshare: () => void; onPeriod: (period: PeriodCode) => void; onReturnIndex?: () => void;
};

const number = new Intl.NumberFormat("zh-CN");
const seconds = (time: string) => time.split(":").reduce((sum, part) => sum * 60 + Number(part), 0) * (time.length === 5 ? 60 : 1);
const sourceFor = (market: string) => ["HK", "US"].includes(market) ? "通达信 MAC MACAuction" : ["SH", "SZ", "BJ"].includes(market) ? "通达信标准 StockAuction" : "暂无竞价路由";
const sideLabel = { buy: "买余", sell: "卖余", balanced: "平衡" };

function AuctionCanvas({ page, previousClose, hovered, decimals }: { page: AuctionPage; previousClose: number | null; hovered: number | null; decimals: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const draw = () => {
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      if (width < 120 || height < 120) return;
      const ratio = window.devicePixelRatio || 1;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.scale(ratio, ratio);
      ctx.font = "11px Cascadia Mono, monospace";
      const left = 70;
      const right = width - 25;
      const top = 26;
      const chartBottom = height * 0.58;
      const zero = height * 0.78;
      const bottom = height - 26;
      const prices = page.rows.map((row) => row.price);
      if (previousClose && previousClose > 0) prices.push(previousClose);
      const min = Math.min(...prices);
      const max = Math.max(...prices);
      const pad = (max - min || max * 0.001) * 0.14;
      const firstTime = page.openingOnly ? page.start : page.rows[0].time;
      const lastTime = page.openingOnly ? page.end : page.rows[page.rows.length - 1].time;
      const start = Math.min(seconds(firstTime), seconds(page.rows[0].time));
      const end = Math.max(seconds(lastTime), seconds(page.rows[page.rows.length - 1].time), start + 1);
      const timeX = (time: string) => left + (seconds(time) - start) / (end - start) * (right - left);
      const priceY = (price: number) => chartBottom - (price - min + pad) / (max - min + 2 * pad) * (chartBottom - top);
      const line = (x1: number, y1: number, x2: number, y2: number, color: string, dashed = false) => {
        ctx.beginPath(); ctx.setLineDash(dashed ? [5, 3] : []); ctx.strokeStyle = color;
        ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.stroke(); ctx.setLineDash([]);
      };
      ctx.fillStyle = "#f3f5f8";
      ctx.fillRect(left, top, right - left, bottom - top);
      if (page.boundary) {
        const x = timeX(page.boundary);
        ctx.fillStyle = "#e9f3ff"; ctx.fillRect(x, top, right - x, bottom - top);
        line(x, top, x, bottom, "#1756a5", true);
        ctx.fillStyle = "#1756a5"; ctx.fillText(page.boundary, x + 5, 17);
      }
      for (let i = 0; i <= 4; i++) {
        const price = min - pad + (max - min + 2 * pad) * (i / 4);
        const y = priceY(price);
        line(left, y, right, y, "#d9e4ef");
        ctx.fillStyle = "#536987"; ctx.fillText(formatPrice(price, decimals), 5, y + 4);
      }
      if (previousClose && previousClose > 0) line(left, priceY(previousClose), right, priceY(previousClose), "#64748b", true);
      line(left, zero, right, zero, "#a4b5c9");
      const largestMatched = Math.max(1, ...page.rows.map((row) => row.matched));
      const largestUnmatched = Math.max(1, ...page.rows.map((row) => row.unmatched));
      const band = Math.max(1, Math.min(6, (right - left) / page.rows.length * 0.8));
      for (const row of page.rows) {
        const x = timeX(row.time);
        const matched = row.matched / largestMatched * (zero - chartBottom - 8);
        ctx.fillStyle = "#4079bd"; ctx.fillRect(x - band / 2, zero - matched, band, matched);
        ctx.fillStyle = row.side === "sell" ? "#077b52" : "#c82534";
        ctx.fillRect(x - band / 2, zero, band, row.unmatched / largestUnmatched * (bottom - zero));
      }
      ctx.beginPath();
      ctx.strokeStyle = "#1756a5";
      ctx.lineWidth = 1.75;
      page.rows.forEach((row, i) => { if (i === 0) ctx.moveTo(timeX(row.time), priceY(row.price)); else ctx.lineTo(timeX(row.time), priceY(row.price)); });
      ctx.stroke();
      const active = page.rows[hovered ?? page.rows.length - 1];
      if (active) {
        const x = timeX(active.time);
        const y = priceY(active.price);
        line(x, top, x, bottom, "#536987", true);
        ctx.beginPath(); ctx.arc(x, y, 3.5, 0, 2 * Math.PI); ctx.fillStyle = "#1756a5"; ctx.fill();
      }
      ctx.fillStyle = "#536987";
      ctx.fillText(firstTime, timeX(firstTime), height - 8);
      ctx.textAlign = "right"; ctx.fillText(lastTime, timeX(lastTime), height - 8);
    };
    const observer = new ResizeObserver(draw);
    observer.observe(canvas);
    draw();
    return () => observer.disconnect();
  }, [page, previousClose, hovered, decimals]);
  return <canvas className="auction-canvas" ref={ref} aria-label="竞价撮合价格、匹配量与未匹配量" />;
}

const localDate = (timezone: string) => new Intl.DateTimeFormat("en-CA", { timeZone: timezone, year: "numeric", month: "2-digit", day: "2-digit" }).format();

export function AuctionPanel({ instrumentKey, market, active, decimals, previousClose, quoteDate, onTimeshare, onPeriod, onReturnIndex }: Props) {
  const [page, setPage] = useState<AuctionPage | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [descending, setDescending] = useState(true);
  const [hovered, setHovered] = useState<number | null>(null);
  const status = page?.status;
  const request = useRef<Promise<AuctionPage> | null>(null);
  const getPage = useEffectEvent(() => page);
  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    let timer: number | undefined;
    let latest = getPage();
    const supported = sourceFor(market) !== "暂无竞价路由";
    async function refresh() {
      if (latest && latest.sessionDate !== localDate(latest.timezone)) {
        latest = null;
        setPage(null);
      }
      if (latest?.status !== "closed" && latest?.status !== "offDay") {
        try {
          request.current ??= invoke<AuctionPage>("auction_series", { instrumentKey })
            .finally(() => { request.current = null; });
          const data = await request.current;
          if (cancelled) return;
          if (data.sessionDate === localDate(data.timezone)) {
            latest = data;
            setPage(data);
          }
          setError("");
        } catch (reason) {
          if (!cancelled) setError(String(reason));
        } finally {
          if (!cancelled) setBusy(false);
        }
      }
      if (!cancelled && supported) {
        timer = window.setTimeout(refresh, latest?.status === "live" ? 5000 : 30_000);
      }
    }
    void refresh();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [instrumentKey, market, attempt, active]);
  const rows = useMemo(() => {
    const indexed = page?.rows.map((row, index) => ({ row, index })) ?? [];
    return descending ? indexed.reverse() : indexed;
  }, [page, descending]);
  const latest = page?.rows[page.rows.length - 1];
  const boundary = page?.boundary;
  const firstLocked = boundary ? page?.rows.find((row) => row.time >= boundary) : undefined;
  const referenceClose = page && quoteDate === page.sessionDate ? previousClose : null;
  const pct = (price: number) => referenceClose && referenceClose > 0 ? (price / referenceClose - 1) * 100 : null;
  return <div className="chart-panel auction-panel" aria-label="集合竞价">
    <div className="chart-toolbar chart-toolbar-periods">
      <div className="period-seg" role="group" aria-label="图表周期">
        <button type="button" onClick={onTimeshare}>分时</button>
        <button type="button" className="active" aria-pressed="true">竞价</button>
        <span className="period-seg-sep" aria-hidden="true" />
        {PRIMARY_PERIOD_OPTIONS.map((period) => <button type="button" key={period.code} onClick={() => onPeriod(period.code)}>{period.shortLabel}</button>)}
      </div>
      {onReturnIndex ? <button type="button" className="quick-return-btn" onClick={onReturnIndex}>← 返回自选标的</button> : null}
      <span className="chart-src-pill" title={page?.host ?? undefined}>{page?.source ?? sourceFor(market)}</span>
      {status !== "closed" && status !== "offDay" ? <button type="button" className="chart-icon-btn" onClick={() => setAttempt((n) => n + 1)}>刷新</button> : null}
    </div>
    <div className="auction-kpis">
      <div><span>竞价路由与时段</span><strong>{page ? page.openingOnly ? `${page.start}–${page.end}` : "按主站记录" : "—"}</strong><small>{page?.timezone ?? sourceFor(market)}</small></div>
      <div><span>最新撮合价</span><strong className={directionClass(latest ? pct(latest.price) : null)}>{latest ? formatPrice(latest.price, decimals) : "—"}</strong><small>{latest ? formatSignedPercent(pct(latest.price)) : "—"}</small></div>
      <div><span>累计匹配量</span><strong>{latest ? number.format(latest.matched) : "—"}</strong></div>
      <div><span>未匹配量</span><strong>{latest ? number.format(latest.unmatched) : "—"}</strong><small>{latest ? sideLabel[latest.side] : "—"}</small></div>
      <div><span>{boundary ? `${boundary} 后撮合价变动` : "竞价状态"}</span><strong>{latest && firstLocked ? formatSignedPercent((latest.price / firstLocked.price - 1) * 100) : "—"}</strong>
        <small>{status === "closed" ? "竞价时段已结束（只读）" : status === "offDay" ? "非交易日" : status === "live" ? "竞价更新中" : status === "before" ? "竞价尚未开始" : "—"}</small></div>
    </div>
    {error ? <div className="phase4c-state" role="alert">{error} <button type="button" onClick={() => onPeriod("101")}>返回日 K</button></div> : null}
    {busy ? <div className="phase4c-state" role="status">正在获取竞价记录…</div> : null}
    {page && rows.length === 0 ? <div className="phase4c-state">该路由暂无竞价记录 <button type="button" onClick={() => onPeriod("101")}>返回日 K</button></div> : null}
    {page && rows.length > 0 ? <div className="auction-layout">
      <div className="auction-plot"><header>撮合价 · 匹配量 / 未匹配量</header><AuctionCanvas page={page} previousClose={referenceClose} hovered={hovered} decimals={decimals} /></div>
      <div className="auction-table" onMouseLeave={() => setHovered(null)}>
        <header>逐笔明细 · 上游日期未确认<button type="button" onClick={() => setDescending((value) => !value)}>{descending ? "最新在前 ↓" : "最早在前 ↑"}</button></header>
        <div className="phase4c-table-scroll"><table className="phase4c-table"><thead><tr><th>时间</th><th>撮合价</th><th>涨跌%</th><th>匹配量</th><th>未匹配</th><th>标志</th></tr></thead>
          <tbody>{rows.map(({ row, index }) => <tr key={index} className={index === hovered ? "selected" : ""} onMouseEnter={() => setHovered(index)}>
            <td>{boundary && row.time >= boundary ? <span title="不可撤单">▣ </span> : null}{row.time}</td><td>{formatPrice(row.price, decimals)}</td>
            <td className={directionClass(pct(row.price))}>{formatSignedPercent(pct(row.price))}</td><td>{number.format(row.matched)}</td><td>{number.format(row.unmatched)}</td><td>{sideLabel[row.side]}</td>
          </tr>)}</tbody></table></div>
      </div>
    </div> : null}
  </div>;
}
