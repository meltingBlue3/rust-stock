
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { formatCst } from "../../chartStudies.ts";
import { formatCompactMoney } from "../../timeshare.ts";
import {
  rowStock, scanNumber, scanPercent, scanTone, stockKey,
  type Progress, type ScanActions, type ScreenPage, type ScreenQuery, type Snapshot, type StockRow,
} from "../../scan.ts";
import { Chips, Empty, Pager, ProgressBar, RowActions, StockButton } from "./controls.tsx";

const patternGroups = [
  ["指标与均线", [
    ["MACD_GOLDEN_FORK", "MACD金叉"], ["KDJ_GOLDEN_FORK", "KDJ金叉"], ["BREAKUP_MA_5DAYS", "向上突破5日均线"],
    ["LONG_AVG_ARRAY", "均线多头排列"], ["SHORT_AVG_ARRAY", "均线空头排列"], ["LOW_FUNDS_INFLOW", "低位资金净流入"], ["HIGH_FUNDS_OUTFLOW", "高位资金净流出"],
  ]],
  ["量价与突破", [
    ["BREAK_THROUGH", "放量突破"], ["UPPER_LARGE_VOLUME", "连涨放量"], ["DOWN_NARROW_VOLUME", "下跌无量"],
    ["HEAVEN_RULE", "天量法则"], ["UPSIDE_VOLUME", "放量上攻"],
  ]],
  ["看涨 K 线形态", [
    ["ONE_DAYANG_LINE", "一根大阳线"], ["TWO_DAYANG_LINES", "两根大阳线"], ["RISE_SUN", "旭日东升"], ["POWER_FULGUN", "强势多方炮"],
    ["RESTORE_JUSTICE", "拨云见日"], ["FIRST_DAWN", "曙光初现"], ["MORNING_STAR", "早晨之星"], ["UPPER_4DAYS", "四串阳"],
    ["UPPER_8DAYS", "八连阳"], ["UPPER_9DAYS", "九连阳"],
  ]],
  ["看跌 / 整理形态", [
    ["DOWN_7DAYS", "七连阴"], ["BEARISH_ENGULFING", "穿头破脚"], ["REVERSING_HAMMER", "倒转锤头"], ["SHOOTING_STAR", "射击之星"],
    ["EVENING_STAR", "黄昏之星"], ["PREGNANT", "身怀六甲"], ["BLACK_CLOUD_TOPS", "乌云盖顶"], ["NARROW_FINISH", "窄幅整理"],
  ]],
] as const;
const thresholds = [
  ["popularity", "人气排名连涨", [3, 5, 7]], ["concern", "7日关注排名", [10, 50, 100]],
  ["rising", "连涨天数", [3, 5, 8]], ["falling", "连跌天数", [3, 5, 8, 10, 14]],
] as const;
const marketOptions = ["上交所主板", "深交所主板", "深交所创业板", "上交所科创板", "北京证券交易所", "上交所风险警示板", "深交所风险警示板"];
const initialQuery: ScreenQuery = { keyword: "", page: 1 };
const compact = (value: number | null) => value == null ? "—" : formatCompactMoney(value);
const volume = (value: number | null) => value == null ? "—" : value >= 1e8 ? (value / 1e8).toFixed(2) + "亿" : value >= 1e4 ? (value / 1e4).toFixed(2) + "万" : value.toLocaleString();

function Sparkline({ row }: { row: StockRow }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [points, setPoints] = useState<number[] | null>(null);
  const input = stockKey(rowStock(row));
  useEffect(() => {
    const node = canvas.current;
    if (!node) return;
    let current = true;
    const observer = new IntersectionObserver((entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      observer.disconnect();
      void invoke<number[]>("scan_sparkline", { input }).then((values) => {
        if (current) setPoints(values);
      }).catch(() => { if (current) setPoints([]); });
    });
    observer.observe(node);
    return () => { current = false; observer.disconnect(); };
  }, [input]);
  useEffect(() => {
    const node = canvas.current;
    const ctx = node?.getContext("2d");
    if (!node || !ctx) return;
    const width = 92, height = 24, dpr = window.devicePixelRatio || 1;
    node.width = width * dpr;
    node.height = height * dpr;
    ctx.scale(dpr, dpr);
    if (!points?.length) {
      ctx.fillStyle = "#74869c";
      ctx.font = "11px sans-serif";
      ctx.fillText(points ? "暂无分时" : "…", 6, 16);
      return;
    }
    const previous = row.previousClose ?? points[0];
    const low = Math.min(previous, ...points);
    const high = Math.max(previous, ...points);
    const y = (price: number) => high === low ? 12 : 2 + (high - price) / (high - low) * 20;
    ctx.setLineDash([3, 2]);
    ctx.strokeStyle = "#a8b7ca";
    ctx.beginPath(); ctx.moveTo(0, y(previous)); ctx.lineTo(width, y(previous)); ctx.stroke();
    ctx.setLineDash([]);
    ctx.strokeStyle = points[points.length - 1] >= previous ? "#c82534" : "#077b52";
    ctx.beginPath();
    points.forEach((price, i) => {
      const x = 2 + (width - 4) * i / Math.max(1, points.length - 1);
      if (i === 0) ctx.moveTo(x, y(price)); else ctx.lineTo(x, y(price));
    });
    ctx.stroke();
  }, [points, row.previousClose]);
  return <canvas ref={canvas} className="scan-spark" aria-label={row.name + "分时走势"} />;
}

function ScreenTable({ rows, online, actions }: { rows: StockRow[]; online: boolean; actions: ScanActions }) {
  const context = online ? "行情条件筛选 · 在线形态选股" : "行情条件筛选 · 本地快照";
  return <div className="scan-table-wrap"><table className="scan-table">
    <thead><tr><th>股票</th><th>最新价</th><th>涨跌幅</th>
      {online ? <><th>分时 · 昨收虚线</th><th>最高 / 最低</th><th>成交量</th></> : null}
      <th>成交额</th><th>换手率</th>{online ? <th>量比</th> : null}<th>所属行业</th><th>所属概念</th>
      {!online ? <><th>交易所</th><th>数据日期</th></> : null}<th>操作</th>
    </tr></thead>
    <tbody>{rows.map((row) => {
      const stock = rowStock(row);
      const concepts = row.concepts.join("、");
      return <tr key={stockKey(stock)}>
        <td><StockButton stock={stock} onClick={() => actions.open(stock, context)} /></td>
        <td>{scanNumber(row.price)}</td><td className={scanTone(row.change)}>{scanPercent(row.change)}</td>
        {online ? <><td><Sparkline row={row} /></td><td>{scanNumber(row.high)} / {scanNumber(row.low)}</td><td>{volume(row.volume)}</td></> : null}
        <td>{compact(row.amount)}</td><td>{row.turnover == null ? "—" : scanNumber(row.turnover) + "%"}</td>
        {online ? <td>{scanNumber(row.volumeRatio)}</td> : null}<td>{row.industry || "—"}</td>
        <td className="scan-ellipsis" title={concepts}>{concepts || "—"}</td>
        {!online ? <><td>{row.market}</td><td>{row.tradeDate ?? "—"}</td></> : null}
        <td><RowActions actions={actions} stock={stock} context={context} showMonitor /></td>
      </tr>;
    })}</tbody>
  </table></div>;
}

export function Screener({ active, enabled, actions, onNavigationChange, snapshot, job, sync, syncBusy, stopping }: {
  active: boolean; enabled: boolean; actions: ScanActions; snapshot?: Snapshot; job?: Progress;
  sync: (stop: boolean) => void; syncBusy: boolean; stopping: boolean;
  onNavigationChange: () => void;
}) {
  const [online, setOnline] = useState(true);
  const [expanded, setExpanded] = useState(true);
  const [draftOnline, setDraftOnline] = useState<ScreenQuery>(initialQuery);
  const [draftLocal, setDraftLocal] = useState<ScreenQuery>(initialQuery);
  const [queryOnline, setOnlineQuery] = useState<ScreenQuery>(initialQuery);
  const [queryLocal, setLocalQuery] = useState<ScreenQuery>(initialQuery);
  const [results, setResults] = useState<Partial<Record<"online" | "local", { page: ScreenPage; query: ScreenQuery }>>>({});
  const [retry, setRetry] = useState(0);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exportNotice, setExportNotice] = useState("");
  const [suggestions, setSuggestions] = useState<StockRow[]>([]);
  const listId = useId();
  const industryId = useId();
  const conceptId = useId();
  const draft = online ? draftOnline : draftLocal;
  const query = online ? queryOnline : queryLocal;
  const setDraft = online ? setDraftOnline : setDraftLocal;
  const setQuery = online ? setOnlineQuery : setLocalQuery;
  const displayed = online ? results.online : results.local;
  const data = displayed?.page;
  const snapshotVersion = online ? null : job?.finishedAt;
  const latestOnlineDate = results.online?.page.rows.reduce((max, row) => row.tradeDate && row.tradeDate > max ? row.tradeDate : max, "");
  const stale = Boolean(snapshot?.tradeDate && latestOnlineDate && snapshot.tradeDate < latestOnlineDate);
  const conditions = (draft.patterns?.length ?? 0) + thresholds.filter(([key]) => Boolean(draft[key])).length;

  useEffect(() => {
    if (!active || !enabled) return;
    let current = true;
    setLoading(true);
    setError("");
    void invoke<ScreenPage>("scan_screen", { online, query }).then((value) => {
      if (current) setResults((previous) => ({ ...previous, [online ? "online" : "local"]: { page: value, query } }));
    }).catch((reason: unknown) => { if (current) setError(String(reason)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [active, enabled, online, query, retry, snapshotVersion]);

  const keyword = draftOnline.keyword;
  useEffect(() => {
    if (!active || !enabled || !online || !keyword.trim()) return;
    let current = true;
    const timer = window.setTimeout(() => {
      void invoke<ScreenPage>("scan_screen", { online: false, query: { page: 1, keyword } })
        .then((page) => { if (current) setSuggestions(page.rows.slice(0, 12)); })
        .catch(() => { if (current) setSuggestions([]); });
    }, 180);
    return () => { current = false; window.clearTimeout(timer); };
  }, [active, enabled, keyword, online]);

  function apply(event: FormEvent) {
    event.preventDefault();
    setQuery({ ...draft, page: 1 });
    setExportNotice("");
  }

  function selectSource(next: boolean) {
    if (next === online) return;
    onNavigationChange();
    setOnline(next);
  }

  async function exportAll() {
    if (!displayed) return;
    setExporting(true);
    setExportNotice("");
    try {
      const path = await invoke<string | null>("scan_export_screen", { online, query: displayed.query });
      if (path) setExportNotice("已导出 " + path);
    } catch (reason) { setExportNotice(String(reason)); }
    finally { setExporting(false); }
  }

  return <section className="scan-card">
    <header className="scan-card-header">
      <div className="scan-segment" role="group" aria-label="选股来源">
        <button type="button" aria-pressed={online} onClick={() => selectSource(true)}>在线形态选股（东财）</button>
        <button type="button" aria-pressed={!online} onClick={() => selectSource(false)}>本地快照</button>
      </div>
      <span className={"scan-source " + (!online && (!snapshot?.complete || stale) ? "warning" : "")}>
        {online ? "东方财富 · xuangu/list" : "SQLite · all_stock_info · " + (snapshot?.tradeDate ?? "待同步")}
      </span>
      <button type="button" className="scan-primary" disabled={syncBusy || job?.running || !enabled} onClick={() => sync(false)}>↻ 同步全市场快照</button>
    </header>
    {job ? <ProgressBar job={job} stopping={stopping} stop={() => sync(true)} /> : null}
    {!online && snapshot ? <div className="scan-snapshot">
      <strong>{snapshot.total.toLocaleString()} 只</strong><span>交易日 {snapshot.tradeDate ?? "—"}</span>
      <span>{snapshot.industries.length} 个行业 · {snapshot.concepts.length} 个概念</span>
      <span>{snapshot.syncedAt ? "同步于 " + formatCst(snapshot.syncedAt / 1000) : "尚未同步"}</span>
      <span>{!snapshot.total ? "" : !snapshot.complete ? "部分记录已保存 · 可重新同步" : stale ? "快照早于在线交易日" : "板块与概念映射已同步"}</span>
    </div> : null}
    <form onSubmit={apply} className="scan-screen-form">
      {online ? <>
        <div className="scan-filter-header"><strong>技术形态与排名条件</strong><button type="button" aria-expanded={expanded} onClick={() => setExpanded((v) => !v)}>{expanded ? "收起筛选" : "展开筛选"}</button></div>
        {expanded ? <>
          <div className="scan-patterns">{patternGroups.map(([label, options]) => <section key={label}>
            <b>{label}</b><Chips label={label} options={options} value={draft.patterns ?? []} onChange={(patterns) => setDraft({ ...draft, patterns })} />
          </section>)}</div>
          <div className="scan-fields">{thresholds.map(([key, label, options]) => <label key={key}>{label}
            <select value={draft[key] ?? 0} onChange={(e) => setDraft({ ...draft, [key]: Number(e.target.value) })}>
              <option value={0}>不限</option>{options.map((n) => <option key={n} value={n}>{key === "concern" ? "前" + n : "≥" + n + " 天"}</option>)}
            </select>
          </label>)}</div>
        </> : <div className="scan-summary">{patternGroups.flatMap(([, opts]) => [...opts]).filter(([key]) => draft.patterns?.includes(key)).map(([key, label]) => <span key={key}>{label}</span>)}{thresholds.filter(([key]) => draft[key]).map(([key, label]) => <span key={key}>{label} {key === "concern" ? "前" : "≥"}{draft[key]}</span>)}</div>}
      </> : <div className="scan-fields">
        <label>交易所<select value={draft.market ?? ""} onChange={(e) => setDraft({ ...draft, market: e.target.value })}><option value="">全部</option>{marketOptions.map((v) => <option key={v}>{v}</option>)}</select></label>
        <label>所属行业<input list={industryId} value={draft.industry ?? ""} onChange={(e) => setDraft({ ...draft, industry: e.target.value })} /></label>
        <datalist id={industryId}>{snapshot?.industries.map((v) => <option key={v} value={v} />)}</datalist>
        <label>所属概念<input list={conceptId} value={draft.concept ?? ""} onChange={(e) => setDraft({ ...draft, concept: e.target.value })} /></label>
        <datalist id={conceptId}>{snapshot?.concepts.map((v) => <option key={v} value={v} />)}</datalist>
        {([["minPrice", "最低价"], ["maxPrice", "最高价"], ["minChange", "最低涨幅 %"], ["maxChange", "最高涨幅 %"]] as const).map(([key, label]) =>
          <label key={key}>{label}<input type="number" step="any" value={draft[key] ?? ""} onChange={(e) => setDraft({ ...draft, [key]: e.target.value ? e.target.valueAsNumber : undefined })} /></label>
        )}
      </div>}
      <div className="scan-toolbar">
        <input aria-label="代码或名称" placeholder="输入代码或名称" list={online ? listId : undefined} value={draft.keyword} onChange={(e) => setDraft({ ...draft, keyword: e.target.value })} />
        <datalist id={listId}>{suggestions.map((row) => <option key={row.code + row.exchange} value={row.code + "." + row.exchange}>{row.name}</option>)}</datalist>
        <button className="scan-primary" type="submit" disabled={!enabled || loading}>{online ? "搜索" : "筛选"}</button>
        <button type="button" onClick={() => { setDraft(initialQuery); setQuery({ ...initialQuery }); }}>重置条件</button>
        {online ? <span>{conditions} 项条件</span> : null}
        <button type="button" className="scan-export" disabled={!data?.total || loading || exporting} onClick={() => void exportAll()}>
          {exporting ? "正在导出…" : online ? "↓ 导出全量 Excel" : "↓ 导出 Excel"}
        </button>
      </div>
    </form>
    {exportNotice ? <p className="scan-feedback" role="status">{exportNotice}</p> : null}
    {error ? <div className="scan-warning" role="alert">{error}<button type="button" onClick={() => setRetry((n) => n + 1)}>重试</button></div> : null}
    {loading ? <p className="scan-feedback" role="status">正在读取行情…</p> : null}
    {!enabled ? <Empty>请在桌面应用中连接行情数据。</Empty> : data?.rows.length ? <ScreenTable rows={data.rows} online={online} actions={actions} />
      : !loading && !error ? <Empty>{!online && !snapshot?.total ? <>本地快照为空 <button type="button" disabled={syncBusy || job?.running} onClick={() => sync(false)}>同步全市场快照</button></> : "没有符合条件的股票。可以放宽筛选条件或重置。"}</Empty> : null}
    {displayed ? <Pager page={displayed.query.page} total={displayed.page.total} hasNext={displayed.page.hasNext} disabled={loading}
      change={(page) => setQuery({ ...displayed.query, page })} /> : null}
  </section>;
}
