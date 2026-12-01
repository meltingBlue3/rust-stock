
import { useState, type ReactNode } from "react";
import { formatCst } from "../../chartStudies.ts";
import { progressPercent, stockKey, trends, type ChartTarget, type Evidence, type Progress, type ScanActions, type Stock } from "../../scan.ts";
import type { PeriodCode } from "../../types.ts";

export const toggle = <T,>(items: T[], value: T) => items.includes(value) ? items.filter((item) => item !== value) : [...items, value];

export function Chips<T extends string>({ label, options, value, onChange }: {
  label: string; options: readonly (readonly [T, string])[]; value: T[]; onChange: (value: T[]) => void;
}) {
  return <div className="scan-chips" role="group" aria-label={label}>
    {options.map(([key, name]) => <button type="button" key={key} aria-pressed={value.includes(key)}
      onClick={() => onChange(toggle(value, key))}>{name}</button>)}
  </div>;
}

export function MultiFilter({ label, options, value, onChange }: {
  label: string; options: string[]; value: string[]; onChange: (value: string[]) => void;
}) {
  const [search, setSearch] = useState("");
  const shown = options.filter((v) => v.toLowerCase().includes(search.trim().toLowerCase())).slice(0, 80);
  return <details className="scan-multi">
    <summary>{label}{value.length ? " · " + value.length : ""}</summary>
    <div>
      <input aria-label={"搜索" + label} placeholder={"搜索" + label} value={search} onChange={(e) => setSearch(e.target.value)} />
      {value.length ? <button type="button" onClick={() => onChange([])}>清除选择</button> : null}
      {shown.map((v) => <label key={v}><input type="checkbox" checked={value.includes(v)} onChange={() => onChange(toggle(value, v))} />{v}</label>)}
      {!shown.length ? <span>无可选项</span> : null}
    </div>
  </details>;
}

export function ProgressBar({ job, stop, stopping }: { job: Progress; stop: () => void; stopping: boolean }) {
  const percent = progressPercent(job);
  const seconds = Math.max(0, Math.round(((job.finishedAt ?? Date.now()) - job.startedAt) / 1000));
  const eta = job.scanned && job.running ? Math.round(seconds * (job.total - job.scanned) / job.scanned) : null;
  const duration = (n: number) => n >= 60 ? Math.floor(n / 60) + "分" + n % 60 + "秒" : n + "秒";
  const partial = job.marketErrors.length > 0 || job.skippedErrors > 0;
  const status = job.running ? (stopping ? "正在停止…" : "运行中") : job.error ? "任务失败" : job.stopped ? "已手动停止" : partial ? "已完成 · 部分样本" : "已完成";
  return <div className={"scan-progress " + (job.error ? "failed" : job.stopped || partial ? "stopped" : "")}>
    <div>
      <strong>{status}</strong><span>{job.scanned.toLocaleString()} / {job.total.toLocaleString()}</span>
      {job.kind === "signal" ? <span>买点 {job.buys} · 卖点 {job.sells}</span> : job.kind === "mass" ? <span>命中 {job.hits}</span> : job.kind === "backtest" ? <span>有效 {job.valid} · 入场 {job.hits}</span> : null}
      {job.skippedErrors > 0 ? <span>取数失败 {job.skippedErrors}</span> : null}
      <span>{job.current}</span>
      <span>耗时 {duration(seconds)}{eta !== null ? " · 预计剩余 " + duration(eta) : ""}</span>
      {job.running ? <button type="button" className="scan-stop" disabled={stopping} onClick={stop}>■ 停止</button> : <small>开始于 {formatCst(job.startedAt / 1000)}</small>}
    </div>
    <progress aria-label="任务进度" max={100} value={job.total || !job.running ? percent : undefined} />
    {job.error ? <p role="alert">{job.error}</p> : null}
    {job.marketErrors.length ? <p>跳过取数失败市场 {job.marketErrors.join("、")}。总数按可用市场标的计算。</p> : null}
  </div>;
}

export function StockButton({ stock, onClick }: { stock: Stock; onClick: () => void }) {
  return <button type="button" className="scan-stock" onClick={onClick}><b>{stock.name}</b><small>{stock.code} · {stock.market}</small></button>;
}

export function RowActions({ actions, stock, context, target, period = "101", showMonitor = false }: {
  actions: ScanActions; stock: Stock; context: string; target?: ChartTarget; period?: PeriodCode; showMonitor?: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const key = stockKey(stock);
  async function run(change: () => Promise<void>) {
    setBusy(true);
    setError("");
    try { await change(); } catch (reason) { setError(String(reason)); } finally { setBusy(false); }
  }
  return <div className="scan-row-actions">
    <button type="button" onClick={() => actions.open(stock, context, target)}>看K线 ↗</button>
    <button type="button" disabled={busy || actions.followed.has(key)} onClick={() => void run(() => actions.follow(stock))}>{actions.followed.has(key) ? "已自选" : "+ 自选"}</button>
    {showMonitor ? <button type="button" disabled={busy || actions.monitored.has(key)} onClick={() => void run(() => actions.monitor(stock, target?.period ?? period))}>{actions.monitored.has(key) ? "已监控" : "+ 监控池"}</button> : null}
    {error ? <small role="alert">{error}</small> : null}
  </div>;
}

export function TrendScore({ evidence }: { evidence: Evidence[] }) {
  const score = evidence.filter((e) => e.hit).length;
  const tooltip = evidence.map((e) => (e.hit ? "✓ " : "— ") + trends[e.key]).join("\n");
  return <span className={"scan-trend score-" + score} title={tooltip} aria-label={tooltip}>
    <b>{score}/{evidence.length}</b><span aria-hidden="true">{evidence.map((e) => <i key={e.key} className={e.hit ? "hit" : ""} />)}</span>
  </span>;
}

export const pageSize = 35;
export function Pager({ page, hasNext, total, change, disabled }: {
  page: number; hasNext: boolean; total: number; change: (page: number) => void; disabled?: boolean;
}) {
  return <div className="scan-pager">
    <span>共 {total.toLocaleString()} 条</span>
    <button type="button" disabled={disabled || page <= 1} onClick={() => change(page - 1)}>上一页</button>
    <strong>第 {page} 页</strong>
    <button type="button" disabled={disabled || !hasNext} onClick={() => change(page + 1)}>下一页</button>
  </div>;
}

export function Empty({ children }: { children: ReactNode }) {
  return <div className="scan-empty">{children}</div>;
}
