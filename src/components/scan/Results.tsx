
import { useMemo, useState } from "react";
import { formatPeriodLabel } from "../../kline.ts";
import { signalLabels } from "../../chartStudies.ts";
import {
  exportSheets, includesStock, resultMetadata, resultMetadataHeaders, scanNumber, scanPercent, scanTone, stockKey, trends,
  type MassHit, type Progress, type ScanActions, type Sheet, type SignalHit, type StockRow,
} from "../../scan.ts";
import { Empty, MultiFilter, Pager, RowActions, StockButton, TrendScore, pageSize } from "./controls.tsx";

export type Mappings = { byKey: Map<string, StockRow>; industries: string[]; concepts: string[] };
type Props = { actions: ScanActions; mappings: Mappings; progress?: Progress; running: boolean; started: boolean };

function coverageSheet(progress: Progress): Sheet {
  return {
    name: "任务信息", headers: [...resultMetadataHeaders, "有效标的", "实际扫描", "计划标的"],
    rows: [[...resultMetadata(progress), progress.valid, progress.scanned, progress.total]],
  };
}

const signalContext = "全市场买卖点扫描";
const massContext = "MASS 反转预警扫描";
const conceptText = (row?: StockRow) => row?.concepts.join("、") ?? "";

function IndustryCells({ row }: { row?: StockRow }) {
  return <><td>{row?.industry || "—"}</td><td className="scan-ellipsis" title={conceptText(row)}>{conceptText(row) || "—"}</td></>;
}

function useMappingFilter(mappings: Mappings, resetPage: () => void) {
  const [industry, setIndustry] = useState<string[]>([]);
  const [concept, setConcept] = useState<string[]>([]);
  const fields = <>
    <MultiFilter label="所属行业" options={mappings.industries} value={industry} onChange={(v) => { setIndustry(v); resetPage(); }} />
    <MultiFilter label="所属概念" options={mappings.concepts} value={concept} onChange={(v) => { setConcept(v); resetPage(); }} />
  </>;
  const selectedIndustries = useMemo(() => new Set(industry), [industry]);
  const selectedConcepts = useMemo(() => new Set(concept), [concept]);
  return { fields, selectedIndustries, selectedConcepts };
}

const matchesMapping = (mapping: StockRow | undefined, industry: Set<string>, concept: Set<string>) =>
  (!industry.size || Boolean(mapping && industry.has(mapping.industry))) &&
  (!concept.size || Boolean(mapping?.concepts.some((label) => concept.has(label))));

type SignalSort = "stock" | "direction" | "score" | "time" | "price" | "latest" | "delta";
const signalValues: Record<SignalSort, (r: SignalHit) => string | number | null> = {
  stock: (r) => stockKey(r.stock), direction: (r) => r.signal.kind, score: (r) => r.signal.score,
  time: (r) => r.signal.time, price: (r) => r.signal.price, latest: (r) => r.latestClose, delta: (r) => r.relativeChange,
};
function compare(a: string | number | null, b: string | number | null) {
  if (a == null || b == null) return (a != null ? 1 : 0) - (b != null ? 1 : 0);
  return typeof a === "number" && typeof b === "number" ? a - b : String(a).localeCompare(String(b));
}

export function SignalResults({ rows, actions, mappings, progress, running, started }: Props & { rows: SignalHit[] }) {
  const [direction, setDirection] = useState("all");
  const [match, setMatch] = useState("any");
  const [routes, setRoutes] = useState<string[]>([]);
  const [page, setPage] = useState(1);
  const [sort, setSort] = useState<{ key: SignalSort; asc: boolean }>({ key: "score", asc: false });
  const [exporting, setExporting] = useState(false);
  const [message, setMessage] = useState("");
  const { fields, selectedIndustries, selectedConcepts } = useMappingFilter(mappings, () => setPage(1));
  const available = useMemo(() => Array.from(new Set(rows.flatMap((r) => r.signal.reasons))).sort(), [rows]);
  const activeRoutes = useMemo(() => routes.filter((route) => available.includes(route)), [routes, available]);
  const visible = useMemo(() => {
    const value = signalValues[sort.key];
    return rows.filter((r) => {
      const mapping = mappings.byKey.get(stockKey(r.stock));
      if (!matchesMapping(mapping, selectedIndustries, selectedConcepts) || (direction !== "all" && direction !== r.signal.kind)) return false;
      const matches = (route: string) => r.signal.reasons.includes(route);
      return !activeRoutes.length || (match === "all" ? activeRoutes.every(matches) : activeRoutes.some(matches));
    }).sort((a, b) => compare(value(a), value(b)) * (sort.asc ? 1 : -1) || b.signal.score - a.signal.score || b.signal.time.localeCompare(a.signal.time));
  }, [rows, mappings.byKey, selectedIndustries, selectedConcepts, direction, activeRoutes, match, sort]);
  const currentPage = Math.min(page, Math.max(1, Math.ceil(visible.length / pageSize)));

  async function save() {
    if (!progress) return;
    setExporting(true); setMessage("");
    try {
      const path = await exportSheets(`全市场买卖点扫描-任务${progress.id}.xlsx`, [{
        name: "买卖点命中", headers: ["股票名称", "代码", "市场", "方向", "信号强度", "信号时间", "距最新根数", "信号价", "最新价", "当日涨跌%", "相对信号涨跌%", "命中信号", "板块/概念"],
        rows: visible.map((r) => {
          const mapping = mappings.byKey.get(stockKey(r.stock));
          return [r.stock.name, r.stock.code, r.stock.market, signalLabels[r.signal.kind],
            r.signal.score, r.signal.time, r.lag, r.signal.price, r.latestClose,
            r.latestChange, r.relativeChange, r.signal.reasons.join("、"), [mapping?.industry, conceptText(mapping)].filter(Boolean).join(" · ")];
        }),
      }, coverageSheet(progress)]);
      if (path) setMessage("已导出 " + path);
    } catch (reason) { setMessage(String(reason)); } finally { setExporting(false); }
  }

  const header = (key: SignalSort, label: string) => <th aria-sort={sort.key === key ? (sort.asc ? "ascending" : "descending") : "none"}>
    <button type="button" onClick={() => { setSort({ key, asc: sort.key === key ? !sort.asc : key === "stock" }); setPage(1); }}>
      {label}{sort.key === key ? (sort.asc ? " ↑" : " ↓") : ""}
    </button>
  </th>;
  return <>
    <div className="scan-toolbar">
      <strong>命中结果</strong>{rows[0] ? <span>{formatPeriodLabel(rows[0].period)}</span> : null}
      <label>方向<select value={direction} onChange={(e) => { setDirection(e.target.value); setPage(1); }}><option value="all">全部</option><option value="buy">买点</option><option value="sell">卖点</option></select></label>
      {fields}
      <MultiFilter label="命中信号" options={available} value={activeRoutes} onChange={(v) => { setRoutes(v); setPage(1); }} />
      <label>匹配<select value={match} onChange={(e) => { setMatch(e.target.value); setPage(1); }}><option value="any">任一</option><option value="all">全部</option></select></label>
      <button className="scan-export" type="button" disabled={!visible.length || exporting} onClick={() => void save()}>{exporting ? "正在导出…" : "↓ 导出 Excel"}</button>
    </div>
    {message ? <p className="scan-feedback" role="status">{message}</p> : null}
    {visible.length ? <>
      <div className="scan-table-wrap"><table className="scan-table">
        <thead><tr>{header("stock", "股票")}{header("direction", "方向")}{header("score", "强度")}{header("time", "信号时间")}
          {header("price", "信号价")}{header("latest", "最新价 / 涨跌幅")}{header("delta", "相对涨跌幅")}
          <th>命中信号</th><th>行业</th><th>概念</th><th>操作</th></tr></thead>
        <tbody>{visible.slice((currentPage - 1) * pageSize, currentPage * pageSize).map((r) => {
          const { signal, stock } = r;
          const target = { period: r.period, time: signal.time, signal };
          const reasons = signal.reasons.join("、");
          return <tr key={stockKey(stock) + signal.time + signal.kind}>
            <td><StockButton stock={stock} onClick={() => actions.open(stock, signalContext, target)} /></td>
            <td><span className={"scan-badge " + signal.kind}>{signalLabels[signal.kind]}</span></td>
            <td title={reasons}><b>{signal.score}/{signal.maximum}</b></td>
            <td>{signal.time}<small>距最新 {r.lag} 根</small></td><td>{scanNumber(signal.price)}</td>
            <td>{scanNumber(r.latestClose)} <small className={scanTone(r.latestChange)}>{scanPercent(r.latestChange)}</small></td>
            <td className={scanTone(r.relativeChange)}>{scanPercent(r.relativeChange)}</td><td className="scan-ellipsis" title={reasons}>{reasons}</td>
            <IndustryCells row={mappings.byKey.get(stockKey(stock))} />
            <td><RowActions actions={actions} stock={stock} context={signalContext} target={target} showMonitor /></td>
          </tr>;
        })}</tbody>
      </table></div>
      <Pager page={currentPage} total={visible.length} hasNext={currentPage * pageSize < visible.length} change={setPage} />
    </> : <Empty>{running ? "正在扫描，命中后将自动显示。" : rows.length ? "当前二次筛选无命中。" : started ? "没有命中。可以放宽时间范围或降低灵敏度。" : "选择市场、周期与灵敏度后开始扫描。"}</Empty>}
  </>;
}

const unitFor = (period: MassHit["period"]) => period === "101" ? "天" : period === "102" ? "周" : "根";
export function MassResults({ rows, actions, mappings, progress, running, started }: Props & { rows: MassHit[] }) {
  const [threshold, setThreshold] = useState("all");
  const [keyword, setKeyword] = useState("");
  const [page, setPage] = useState(1);
  const [exporting, setExporting] = useState(false);
  const [message, setMessage] = useState("");
  const { fields, selectedIndustries, selectedConcepts } = useMappingFilter(mappings, () => setPage(1));
  const visible = useMemo(() => rows.filter((r) => matchesMapping(mappings.byKey.get(stockKey(r.stock)), selectedIndustries, selectedConcepts) &&
    (threshold === "all" || r.adaptive === (threshold === "adaptive")) && includesStock(r.stock, keyword))
    .sort((a, b) => b.trendScore - a.trendScore || (b.mi - b.enter) - (a.mi - a.enter) || stockKey(a.stock).localeCompare(stockKey(b.stock))),
  [rows, mappings.byKey, selectedIndustries, selectedConcepts, threshold, keyword]);
  const currentPage = Math.min(page, Math.max(1, Math.ceil(visible.length / pageSize)));

  async function save() {
    if (!progress) return;
    setExporting(true); setMessage("");
    try {
      const path = await exportSheets(`MASS预警扫描-任务${progress.id}.xlsx`, [{
        name: "MASS预警", headers: ["股票名称", "代码", "市场", "周期", "最新价", "最新涨跌%", "MI值", "进入线", "阈值类型",
          "预警持续" + unitFor(visible[0].period) + "数", "预警起始", "趋势分（满足/参与）", "趋势证据", "MA20", "MA60"],
        rows: visible.map((r) => [r.stock.name, r.stock.code, r.stock.market, formatPeriodLabel(r.period), r.close, r.change, r.mi,
          r.enter, r.adaptive ? "自适应 P90" : "经典", r.zoneBars, r.zoneStart, r.trendScore + "/" + r.evidence.length,
          r.evidence.filter((e) => e.hit).map((e) => trends[e.key]).join("、"), r.ma20, r.ma60]),
      }, coverageSheet(progress)]);
      if (path) setMessage("已导出 " + path);
    } catch (reason) { setMessage(String(reason)); } finally { setExporting(false); }
  }

  return <>
    <div className="scan-toolbar">
      <strong>命中结果</strong><label>阈值类型<select value={threshold} onChange={(e) => { setThreshold(e.target.value); setPage(1); }}>
        <option value="all">全部</option><option value="adaptive">自适应 P90</option><option value="classic">经典回退</option>
      </select></label>
      {fields}
      <input placeholder="代码或名称" aria-label="筛选代码或名称" value={keyword} onChange={(e) => { setKeyword(e.target.value); setPage(1); }} />
      <button className="scan-export" type="button" disabled={!visible.length || exporting} onClick={() => void save()}>{exporting ? "正在导出…" : "↓ 导出 Excel"}</button>
    </div>
    {message ? <p className="scan-feedback" role="status">{message}</p> : null}
    {visible.length ? <>
      <div className="scan-table-wrap"><table className="scan-table">
        <thead><tr><th>股票</th><th>周期</th><th>最新价 / 涨跌幅</th><th>MI / 进入线</th><th>预警持续</th><th>趋势分</th><th>MA20 / MA60</th><th>行业</th><th>概念</th><th>操作</th></tr></thead>
        <tbody>{visible.slice((currentPage - 1) * pageSize, currentPage * pageSize).map((r) => {
          const target = { period: r.period, time: r.zoneStart, massEnd: r.day };
          return <tr key={stockKey(r.stock)}><td><StockButton stock={r.stock} onClick={() => actions.open(r.stock, massContext, target)} /></td>
            <td>{formatPeriodLabel(r.period)}</td><td>{scanNumber(r.close)}<small className={scanTone(r.change)}>{scanPercent(r.change)}</small></td>
            <td title={"离开线 " + scanNumber(r.exit)}><b>{scanNumber(r.mi)}</b> / {scanNumber(r.enter)}
              <small>差值 {r.mi >= r.enter ? "+" : ""}{scanNumber(r.mi - r.enter)} · {r.adaptive ? "自适应 P90" : "经典 27 / 26.5"}</small></td>
            <td><span className={"scan-badge zone-" + (r.zoneBars <= 3 ? "new" : r.zoneBars <= 7 ? "active" : r.zoneBars <= 15 ? "long" : "extended")}>{r.zoneBars} {unitFor(r.period)}</span><small>{r.zoneStart}</small></td>
            <td><TrendScore evidence={r.evidence} /></td><td>{scanNumber(r.ma20)} / {scanNumber(r.ma60)}</td>
            <IndustryCells row={mappings.byKey.get(stockKey(r.stock))} />
            <td><RowActions actions={actions} stock={r.stock} context={massContext} target={target} showMonitor /></td>
          </tr>;
        })}</tbody>
      </table></div>
      <Pager page={currentPage} total={visible.length} hasNext={currentPage * pageSize < visible.length} change={setPage} />
    </> : <Empty>{running ? "正在扫描 MASS 预警…" : rows.length ? "当前二次筛选无命中。" : started ? "没有符合条件的 MASS 预警。" : "选择趋势证据与持续度后开始扫描。"}</Empty>}
  </>;
}
